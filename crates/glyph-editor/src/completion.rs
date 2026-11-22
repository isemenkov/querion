//! Completion items from a directory's entries, a language server and
//! the words of the open documents: ranking against the typed word,
//! snippet text made plain, and the edits accepting one makes.

use std::cmp::Reverse;

use glyph_core::{Edit, RopeSlice};
use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use crate::motion::{Class, class_of};
use crate::path_complete;
use crate::popup::Doc;

/// The text from `start` to `end` replaced by `text`, in chars of the
/// text the request was made on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

/// Where a menu item comes from; the menu shows them in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Source {
    /// An entry of the directory a path before the cursor names.
    Path,
    #[default]
    Server,
    Words,
}

/// The `CompletionItemKind` of text, which word items show.
pub const TEXT_KIND: u32 = 1;

/// One item of a completion answer, its ranges in chars of the text the
/// request was made on.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompletionItem {
    pub source: Source,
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
    pub deprecated: bool,
    pub preselect: bool,
    pub sort_text: Option<String>,
    pub filter_text: Option<String>,
    pub insert_text: Option<String>,
    /// The text is snippet syntax.
    pub snippet: bool,
    pub edit: Option<TextEdit>,
    /// Edits elsewhere, such as an import.
    pub additional: Vec<TextEdit>,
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

    fn sort(&self) -> &str {
        self.sort_text.as_deref().unwrap_or(&self.label)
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

    /// The text accepting inserts, as the server gave it.
    #[must_use]
    pub fn new_text(&self) -> &str {
        self.edit
            .as_ref()
            .map(|edit| edit.text.as_str())
            .or(self.insert_text.as_deref())
            .unwrap_or(&self.label)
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

/// Each item's place by source, then by sort text (path and word items
/// keep their order), then by order; computed once per answer so ranking
/// compares numbers.
#[must_use]
pub fn sort_order(items: &[CompletionItem]) -> Vec<u32> {
    let mut by_sort: Vec<usize> = (0..items.len()).collect();
    by_sort.sort_by(|&a, &b| {
        let (x, y) = (&items[a], &items[b]);
        x.source
            .cmp(&y.source)
            .then_with(|| match x.source {
                Source::Server => x.sort().cmp(y.sort()),
                Source::Path | Source::Words => std::cmp::Ordering::Equal,
            })
            .then(a.cmp(&b))
    });
    let mut order = vec![0; items.len()];
    for (place, n) in by_sort.into_iter().enumerate() {
        order[n] = u32::try_from(place).unwrap_or(u32::MAX);
    }
    order
}

/// The items matching `query` as indices, best first: by source, folders
/// before files among path items, then by score, then by `order` (from
/// `sort_order`); with an empty query the preselected first.
#[must_use]
pub fn rank(items: &[CompletionItem], order: &[u32], query: &str) -> Vec<usize> {
    let mut matcher = Matcher::new(Config::DEFAULT);
    let pattern = Pattern::new(
        query,
        CaseMatching::Smart,
        Normalization::Smart,
        AtomKind::Fuzzy,
    );
    let mut buf = Vec::new();
    let empty = query.is_empty();
    let mut scored: Vec<(Source, bool, bool, Reverse<u32>, u32, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(n, item)| {
            let score = if empty {
                0
            } else {
                pattern.score(haystack(item.filter(), &mut buf), &mut matcher)?
            };
            let place = order.get(n).copied().unwrap_or(u32::MAX);
            Some((
                item.source,
                item.source == Source::Path && !path_complete::is_folder(item),
                !(empty && item.preselect),
                Reverse(score),
                place,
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

fn haystack<'a>(label: &'a str, buf: &'a mut Vec<char>) -> Utf32Str<'a> {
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
    let chars: Vec<char> = snippet.chars().collect();
    let mut out = String::new();
    let mut cursor = None;
    let mut at = 0;
    parse_snippet(&chars, &mut at, &mut out, &mut cursor, false);
    (out, cursor)
}

fn parse_snippet(
    chars: &[char],
    at: &mut usize,
    out: &mut String,
    cursor: &mut Option<usize>,
    nested: bool,
) {
    while let Some(&c) = chars.get(*at) {
        match c {
            '\\' if chars
                .get(*at + 1)
                .is_some_and(|next| matches!(next, '$' | '}' | '\\' | ',' | '|')) =>
            {
                out.push(chars[*at + 1]);
                *at += 2;
            }
            '}' if nested => return,
            '$' => {
                *at += 1;
                dollar(chars, at, out, cursor);
            }
            _ => {
                out.push(c);
                *at += 1;
            }
        }
    }
}

/// After a `$`.
fn dollar(chars: &[char], at: &mut usize, out: &mut String, cursor: &mut Option<usize>) {
    let digits = |at: &mut usize| {
        let start = *at;
        while chars.get(*at).is_some_and(char::is_ascii_digit) {
            *at += 1;
        }
        chars[start..*at].iter().collect::<String>()
    };
    let name = |at: &mut usize| {
        let start = *at;
        while chars
            .get(*at)
            .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_')
        {
            *at += 1;
        }
        chars[start..*at].iter().collect::<String>()
    };
    match chars.get(*at) {
        Some(c) if c.is_ascii_digit() => {
            if digits(at) == "0" && cursor.is_none() {
                *cursor = Some(out.chars().count());
            }
        }
        Some('{') => {
            *at += 1;
            let tabstop = chars.get(*at).is_some_and(char::is_ascii_digit);
            let id = if tabstop { digits(at) } else { name(at) };
            if id.is_empty() {
                out.push_str("${");
                return;
            }
            if tabstop && id == "0" && cursor.is_none() {
                *cursor = Some(out.chars().count());
            }
            match chars.get(*at) {
                Some('}') => *at += 1,
                Some(':') => {
                    *at += 1;
                    parse_snippet(chars, at, out, cursor, true);
                    *at += 1;
                }
                Some('|') => {
                    *at += 1;
                    let mut first = String::new();
                    let mut in_first = true;
                    while let Some(&c) = chars.get(*at) {
                        *at += 1;
                        match c {
                            '\\' => {
                                if let Some(&next) = chars.get(*at) {
                                    if in_first {
                                        first.push(next);
                                    }
                                    *at += 1;
                                }
                            }
                            ',' => in_first = false,
                            '|' => break,
                            c if in_first => first.push(c),
                            _ => {}
                        }
                    }
                    out.push_str(&first);
                    if chars.get(*at) == Some(&'}') {
                        *at += 1;
                    }
                }
                _ => {
                    while chars.get(*at).is_some_and(|c| *c != '}') {
                        *at += 1;
                    }
                    *at += 1;
                }
            }
        }
        Some(c) if c.is_ascii_alphabetic() || *c == '_' => {
            name(at);
        }
        _ => out.push('$'),
    }
}

/// The edits accepting `text` makes: `start..cursor` of the primary
/// cursor replaced, then the same at every other cursor whose text
/// before it is the primary's replaced text, then `additional` where it
/// does not overlap them; sorted, with the index of each cursor edit.
#[must_use]
pub fn accept_edits(
    text: RopeSlice<'_>,
    start: usize,
    primary: usize,
    others: &[usize],
    new_text: &str,
    additional: &[TextEdit],
) -> (Vec<Edit>, Vec<usize>) {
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
    let mut kept: Vec<(usize, usize)> = Vec::new();
    for (from, to) in main {
        if kept.last().is_none_or(|&(_, end)| from >= end) {
            kept.push((from, to));
        }
    }
    let overlaps = |from: usize, to: usize| kept.iter().any(|&(a, b)| from < b && a < to);
    let mut edits: Vec<(Edit, bool)> = kept
        .iter()
        .map(|&(from, to)| (Edit::replace(from, to, new_text), true))
        .collect();
    let len_chars = text.len_chars();
    for edit in additional {
        let (from, to) = (edit.start.min(len_chars), edit.end.min(len_chars));
        if from <= to && !overlaps(from, to) {
            edits.push((Edit::replace(from, to, edit.text.clone()), false));
        }
    }
    edits.sort_by_key(|(edit, main)| (edit.from, edit.to, *main));
    let mut out: Vec<Edit> = Vec::new();
    let mut mains = Vec::new();
    let mut end = 0;
    for (edit, main) in edits {
        if edit.from < end {
            continue;
        }
        end = edit.to;
        if main {
            mains.push(out.len());
        }
        out.push(edit);
    }
    (out, mains)
}

#[cfg(test)]
mod tests {
    use glyph_core::Rope;

    use super::*;

    fn item(label: &str) -> CompletionItem {
        CompletionItem {
            label: label.to_owned(),
            ..CompletionItem::default()
        }
    }

    fn labels(items: &[CompletionItem], query: &str) -> Vec<String> {
        rank(items, &sort_order(items), query)
            .into_iter()
            .map(|n| items[n].label.clone())
            .collect()
    }

    #[test]
    fn ranked_by_score_then_sort_text_then_order() {
        let items = vec![
            item("into_iter"),
            item("iter"),
            CompletionItem {
                sort_text: Some("0".to_owned()),
                ..item("iter_mut")
            },
            item("len"),
            CompletionItem {
                filter_text: Some("zz".to_owned()),
                ..item("iterate")
            },
        ];
        assert_eq!(labels(&items, "iter"), ["iter_mut", "iter", "into_iter"]);
        assert_eq!(labels(&items, "zz"), ["iterate"]);
        assert_eq!(labels(&items, "qq"), Vec::<String>::new());
        let same = vec![item("b"), item("a"), item("b")];
        assert_eq!(rank(&same, &sort_order(&same), ""), [1, 0, 2]);
        assert_eq!(sort_order(&same), [1, 0, 2]);
    }

    #[test]
    fn server_items_come_before_words_which_keep_their_order() {
        let items = vec![
            CompletionItem::word("iterate".to_owned(), None),
            CompletionItem::word("item".to_owned(), Some("b.md".to_owned())),
            item("zitem"),
            item("item_mut"),
        ];
        assert_eq!(sort_order(&items), [2, 3, 1, 0]);
        assert_eq!(
            labels(&items, "it"),
            ["item_mut", "zitem", "iterate", "item"]
        );
        assert_eq!(labels(&items, ""), ["item_mut", "zitem", "iterate", "item"]);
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
        let (edits, mains) = accept_edits(text, 0, 2, &[7, 12], "abc", &[]);
        assert_eq!(
            edits,
            [Edit::replace(0, 2, "abc"), Edit::replace(5, 7, "abc")]
        );
        assert_eq!(mains, [0, 1]);
    }

    #[test]
    fn additional_edits_go_where_they_do_not_overlap() {
        let rope = Rope::from_str("use a;\nfo");
        let text = rope.slice(..);
        let import = TextEdit {
            start: 0,
            end: 0,
            text: "use b;\n".to_owned(),
        };
        let clash = TextEdit {
            start: 8,
            end: 9,
            text: "x".to_owned(),
        };
        let (edits, mains) = accept_edits(text, 7, 9, &[], "foo", &[import, clash]);
        assert_eq!(
            edits,
            [Edit::insert(0, "use b;\n"), Edit::replace(7, 9, "foo")]
        );
        assert_eq!(mains, [1]);
    }

    #[test]
    fn cursors_before_the_primary_word_are_skipped() {
        let rope = Rope::from_str("x ab");
        let (edits, mains) = accept_edits(rope.slice(..), 2, 4, &[1, 4], "abc", &[]);
        assert_eq!(edits, [Edit::replace(2, 4, "abc")]);
        assert_eq!(mains, [0]);
    }

    #[test]
    fn additional_edits_touching_the_word_stay_and_overlapping_ones_go() {
        let rope = Rope::from_str("abcdefghij");
        let text = rope.slice(..);
        let edit = |start, end| TextEdit {
            start,
            end,
            text: "x".to_owned(),
        };
        let accept = |additional: &[TextEdit]| accept_edits(text, 4, 6, &[], "w", additional);
        assert_eq!(
            accept(&[edit(2, 4), edit(6, 8)]),
            (
                vec![
                    Edit::replace(2, 4, "x"),
                    Edit::replace(4, 6, "w"),
                    Edit::replace(6, 8, "x")
                ],
                vec![1]
            )
        );
        assert_eq!(
            accept(&[edit(4, 4), edit(6, 6)]),
            (
                vec![
                    Edit::insert(4, "x"),
                    Edit::replace(4, 6, "w"),
                    Edit::insert(6, "x")
                ],
                vec![1]
            )
        );
        let only_the_word = (vec![Edit::replace(4, 6, "w")], vec![0]);
        assert_eq!(accept(&[edit(3, 5)]), only_the_word);
        assert_eq!(accept(&[edit(5, 7)]), only_the_word);
        assert_eq!(accept(&[edit(5, 5)]), only_the_word);
        assert_eq!(accept(&[edit(4, 6)]), only_the_word);
        assert_eq!(accept(&[edit(7, 6)]), only_the_word);
    }
}
