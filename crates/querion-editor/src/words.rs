//! The words of the open documents for the completion menu: each
//! document's set, built on a worker, and the candidates scored against
//! the typed word when the menu opens.

use std::cmp::{Ordering, Reverse};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::time::{Duration, Instant};

use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use querion_core::RopeSlice;

use crate::document::{Document, DocumentId};
use crate::editor::Editor;
use crate::motion::{Class, class_of};
use crate::request::Request;

/// Chars a word has at least.
pub const WORD_MIN: usize = 3;
/// Distinct words a document's set holds at most.
pub const WORD_CAP: usize = 50_000;
/// Bytes a document has at most to be indexed.
pub const INDEX_LIMIT: usize = 8 * 1024 * 1024;
/// Word candidates a menu keeps at most.
pub const WORD_ITEMS: usize = 200;
/// Time after a document's last edit before its words are indexed again.
pub const REINDEX_DELAY: Duration = Duration::from_secs(1);

/// A text's distinct words, each with how often it occurs, sorted; kept
/// in one buffer, so going through them all reads memory in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WordSet {
    text: String,
    /// Where each word ends in `text`.
    ends: Vec<usize>,
    counts: Vec<u32>,
    /// Each word's `mask`.
    masks: Vec<u64>,
}

/// A bit for each ASCII letter, case folded, digit and `_` in `text`, and
/// the top bit for any other char; a word can match a query only when it
/// has every bit of the query's.
fn mask(text: &str) -> u64 {
    text.bytes().fold(0, |mask, byte| {
        mask | match byte.to_ascii_lowercase() {
            b @ b'a'..=b'z' => 1 << (b - b'a'),
            b @ b'0'..=b'9' => 1 << (26 + b - b'0'),
            b'_' => 1 << 36,
            _ => 1 << 63,
        }
    })
}

impl WordSet {
    #[must_use]
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    fn word(&self, n: usize) -> &str {
        let start = n.checked_sub(1).map_or(0, |before| self.ends[before]);
        &self.text[start..self.ends[n]]
    }

    /// How often `word` occurs; 0 when it does not.
    #[must_use]
    pub fn count(&self, word: &str) -> u32 {
        let (mut low, mut high) = (0, self.len());
        while low < high {
            let mid = low + (high - low) / 2;
            match self.word(mid).cmp(word) {
                Ordering::Less => low = mid + 1,
                Ordering::Greater => high = mid,
                Ordering::Equal => return self.counts[mid],
            }
        }
        0
    }

    /// The words in order.
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        let mut start = 0;
        self.ends.iter().map(move |&end| {
            let word = &self.text[start..end];
            start = end;
            word
        })
    }
}

/// The words of `text`: its maximal runs of word chars of at least
/// `WORD_MIN` chars not starting with a digit, at most `WORD_CAP`
/// distinct ones, the first found kept.
#[must_use]
pub fn scan(text: RopeSlice<'_>) -> WordSet {
    let mut counts = Counts::default();
    let mut carry = String::new();
    'text: for chunk in text.chunks() {
        let bytes = chunk.as_bytes();
        let mut start = (!carry.is_empty()).then_some(0);
        let mut at = 0;
        while at < bytes.len() {
            let byte = bytes[at];
            let (word, len) = if byte.is_ascii() {
                (ASCII_WORD[usize::from(byte)], 1)
            } else {
                let c = chunk[at..].chars().next().unwrap_or(' ');
                (class_of(c) == Class::Word, c.len_utf8())
            };
            if word {
                start.get_or_insert(at);
            } else if let Some(from) = start.take() {
                let full = if carry.is_empty() {
                    counts.add(&chunk[from..at])
                } else {
                    carry.push_str(&chunk[from..at]);
                    let full = counts.add(&carry);
                    carry.clear();
                    full
                };
                if full {
                    break 'text;
                }
            }
            at += len;
        }
        if let Some(from) = start {
            carry.push_str(&chunk[from..]);
        }
    }
    if !carry.is_empty() {
        counts.add(&carry);
    }
    let mut words: Vec<(Box<str>, u32)> = counts.map.into_iter().collect();
    words.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let mut set = WordSet {
        text: String::with_capacity(words.iter().map(|(word, _)| word.len()).sum()),
        ends: Vec::with_capacity(words.len()),
        counts: Vec::with_capacity(words.len()),
        masks: Vec::with_capacity(words.len()),
    };
    for (word, count) in words {
        set.text.push_str(&word);
        set.ends.push(set.text.len());
        set.counts.push(count);
        set.masks.push(mask(&word));
    }
    set
}

const ASCII_WORD: [bool; 128] = {
    let mut table = [false; 128];
    let mut byte: u8 = 0;
    while byte < 128 {
        table[byte as usize] = byte.is_ascii_alphanumeric() || byte == b'_';
        byte += 1;
    }
    table
};

#[derive(Default)]
struct Counts {
    map: HashMap<Box<str>, u32, BuildHasherDefault<WordHasher>>,
}

impl Counts {
    /// Counts `word` when it is one; true once a new word finds the set
    /// full.
    fn add(&mut self, word: &str) -> bool {
        if word.len() < WORD_MIN
            || word.starts_with(|c: char| c.is_numeric())
            || (!word.is_ascii() && word.chars().count() < WORD_MIN)
        {
            return false;
        }
        if let Some(count) = self.map.get_mut(word) {
            *count = count.saturating_add(1);
        } else if self.map.len() < WORD_CAP {
            self.map.insert(word.into(), 1);
        } else {
            return true;
        }
        false
    }
}

/// An FxHash-style hasher: the keys are a document's own words, so
/// resisting flooding buys nothing, and `SipHash` took most of a scan.
#[derive(Default)]
struct WordHasher(u64);

impl Hasher for WordHasher {
    fn write(&mut self, bytes: &[u8]) {
        const SEED: u64 = 0x51_7c_c1_b7_27_22_0a_95;
        let (chunks, rest) = bytes.as_chunks::<8>();
        for &chunk in chunks {
            self.0 = (self.0.rotate_left(5) ^ u64::from_le_bytes(chunk)).wrapping_mul(SEED);
        }
        for &byte in rest {
            self.0 = (self.0.rotate_left(5) ^ u64::from(byte)).wrapping_mul(SEED);
        }
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

/// The words of `lines` of `text`, at most `LINES_CAP` lines from the
/// first.
#[must_use]
pub fn scan_lines(text: RopeSlice<'_>, lines: std::ops::Range<usize>) -> WordSet {
    let last = text.len_lines();
    let from = lines.start.min(last);
    let to = lines
        .end
        .min(last)
        .min(from.saturating_add(LINES_CAP))
        .max(from);
    scan(text.slice(text.line_to_char(from)..text.line_to_char(to)))
}

/// Lines `scan_lines` reads at most.
pub const LINES_CAP: usize = 1000;

/// A document's words and when they are asked for again.
#[derive(Debug, Clone, Default)]
pub(crate) struct WordState {
    pub(crate) set: WordSet,
    /// The version `set` was built for.
    pub(crate) version: Option<u64>,
    /// The version the last index was asked for at.
    pub(crate) asked: Option<u64>,
    /// When an edited document's index is due, for its version then.
    pub(crate) due: Option<(u64, Instant)>,
}

/// Where candidates come from, best first: the words and the detail
/// their items show.
#[derive(Debug, Clone, Copy)]
pub struct WordSource<'a> {
    pub words: &'a WordSet,
    pub detail: Option<&'a str>,
}

/// One word for the menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub word: String,
    pub detail: Option<String>,
}

/// The best `limit` words of `sources` for `query`, each once with the
/// detail of the first source holding it: by score, then by source,
/// then in order; `skip` left out. The score is the matcher's greedy
/// one, which costs a fraction of its best; the menu ranks the words
/// kept by the best score.
#[must_use]
pub fn candidates(
    sources: &[WordSource<'_>],
    query: &str,
    skip: &dyn Fn(&str) -> bool,
    limit: usize,
) -> Vec<Candidate> {
    let pattern = Pattern::new(
        query,
        CaseMatching::Smart,
        Normalization::Smart,
        AtomKind::Fuzzy,
    );
    let fold = !query.chars().any(char::is_uppercase);
    let mut config = Config::DEFAULT;
    config.ignore_case = fold;
    config.normalize = query
        .chars()
        .all(|c| nucleo_matcher::chars::normalize(c) == c);
    let mut matcher = Matcher::new(config);
    let needle = pattern.atoms.first().map(|atom| atom.needle_text());
    let mut buf = Vec::new();
    let ascii = query
        .is_ascii()
        .then(|| query.as_bytes().to_ascii_lowercase())
        .filter(|_| fold);
    let wanted = if query.is_ascii() { mask(query) } else { 0 };
    let mut scored: Vec<(Reverse<u16>, usize, usize, &str)> = Vec::new();
    for (from, source) in sources.iter().enumerate() {
        let words = source.words;
        for n in 0..words.len() {
            let has = words.masks[n];
            if has & wanted != wanted && has & (1 << 63) == 0 {
                continue;
            }
            let word = words.word(n);
            let score = match needle {
                None => 0,
                Some(needle) => {
                    if let Some(lower) = &ascii
                        && word.is_ascii()
                        && !folded_subsequence(word.as_bytes(), lower)
                    {
                        continue;
                    }
                    let Some(score) = matcher.fuzzy_match_greedy(haystack(word, &mut buf), needle)
                    else {
                        continue;
                    };
                    score
                }
            };
            let earlier = sources[..from]
                .iter()
                .any(|source| source.words.count(word) > 0);
            if earlier || skip(word) {
                continue;
            }
            scored.push((Reverse(score), from, n, word));
        }
    }
    if scored.len() > limit {
        if limit == 0 {
            return Vec::new();
        }
        scored.select_nth_unstable(limit - 1);
        scored.truncate(limit);
    }
    scored.sort_unstable();
    scored
        .into_iter()
        .map(|(_, from, _, word)| Candidate {
            word: word.to_owned(),
            detail: sources[from].detail.map(str::to_owned),
        })
        .collect()
}

/// Whether `needle`, lowercase ASCII, is a subsequence of `word` with
/// its case folded: what a fuzzy match of ASCII needs, checked before
/// the matcher, which costs several times more per word.
fn folded_subsequence(word: &[u8], needle: &[u8]) -> bool {
    let mut wanted = needle.iter();
    let mut next = wanted.next();
    for byte in word {
        match next {
            Some(&want) if byte.to_ascii_lowercase() == want => next = wanted.next(),
            Some(_) => {}
            None => break,
        }
    }
    next.is_none()
}

/// Whether the document's words are indexed: a file's text not over
/// `INDEX_LIMIT`.
fn indexed(doc: &Document) -> bool {
    doc.generated.is_none() && doc.rope.len_bytes() <= INDEX_LIMIT
}

impl Editor {
    /// Whether the completion menu offers words.
    pub(crate) const fn words_on(&self) -> bool {
        self.window.popups.settings.words
    }

    /// Drops every document's words, when word completion is turned off.
    pub(crate) fn forget_words(&mut self) {
        for doc in self.documents.values_mut() {
            doc.words = WordState::default();
        }
    }

    /// Asks for the words of every document never indexed, and starts
    /// the wait of one edited since its last index.
    pub(crate) fn queue_word_index(&mut self) {
        if !self.words_on() {
            return;
        }
        let now = Instant::now();
        for (&document, doc) in &mut self.documents {
            if !indexed(doc) {
                doc.words = WordState::default();
                continue;
            }
            let words = &mut doc.words;
            match words.asked {
                Some(asked) if asked == doc.version => words.due = None,
                Some(_) => {
                    if words.due.is_none_or(|(version, _)| version != doc.version) {
                        words.due = Some((doc.version, now + REINDEX_DELAY));
                    }
                }
                None => {
                    words.asked = Some(doc.version);
                    words.due = None;
                    self.requests.push(Request::IndexWords {
                        document,
                        version: doc.version,
                        text: doc.rope.clone(),
                    });
                }
            }
        }
    }

    /// When an edited document's index is due.
    pub(crate) fn words_deadline(&self) -> Option<Instant> {
        self.documents
            .values()
            .filter_map(|doc| doc.words.due.map(|(_, at)| at))
            .min()
    }

    /// Asks for the indexes due at `now`.
    pub(crate) fn words_tick(&mut self, now: Instant) {
        for (&document, doc) in &mut self.documents {
            let words = &mut doc.words;
            let Some((version, at)) = words.due else {
                continue;
            };
            if at > now {
                continue;
            }
            words.due = None;
            if version != doc.version {
                continue;
            }
            words.asked = Some(version);
            self.requests.push(Request::IndexWords {
                document,
                version,
                text: doc.rope.clone(),
            });
        }
    }

    /// The answer to `Request::IndexWords`: the words replaced when
    /// taken, else `set` back, for a document gone, with word completion
    /// off, or older than the words held. Either is the caller's to free.
    ///
    /// # Errors
    ///
    /// `set` when dropped.
    pub fn words_result(
        &mut self,
        document: DocumentId,
        version: u64,
        set: WordSet,
    ) -> Result<WordSet, WordSet> {
        if !self.words_on() {
            return Err(set);
        }
        let Some(doc) = self.documents.get_mut(&document) else {
            return Err(set);
        };
        if doc.words.version.is_some_and(|held| held > version) {
            return Err(set);
        }
        doc.words.version = Some(version);
        Ok(std::mem::replace(&mut doc.words.set, set))
    }

    /// The words a document holds, as last indexed.
    #[must_use]
    pub fn document_words(&self, document: DocumentId) -> Option<&WordSet> {
        self.documents.get(&document).map(|doc| &doc.words.set)
    }
}

fn haystack<'a>(word: &'a str, buf: &'a mut Vec<char>) -> Utf32Str<'a> {
    if word.is_ascii() {
        return Utf32Str::Ascii(word.as_bytes());
    }
    buf.clear();
    buf.extend(word.chars());
    Utf32Str::Unicode(buf)
}

#[cfg(test)]
mod tests {
    use std::fmt::Write;

    use proptest::prelude::*;
    use querion_core::Rope;

    use super::*;

    fn words(text: &str) -> Vec<(String, u32)> {
        let set = scan(Rope::from_str(text).slice(..));
        set.iter()
            .map(|word| (word.to_owned(), set.count(word)))
            .collect()
    }

    fn owned(pairs: &[(&str, u32)]) -> Vec<(String, u32)> {
        pairs.iter().map(|&(w, c)| (w.to_owned(), c)).collect()
    }

    #[test]
    fn words_are_runs_of_word_chars_of_three_or_more() {
        assert_eq!(
            words("foo_bar(x, ab) foo_bar.baz\nété 12ab x12 _ab"),
            owned(&[
                ("_ab", 1),
                ("baz", 1),
                ("foo_bar", 2),
                ("x12", 1),
                ("été", 1)
            ])
        );
        assert_eq!(words(""), owned(&[]));
        assert_eq!(words("ab"), owned(&[]));
        assert_eq!(words("abc"), owned(&[("abc", 1)]));
        assert_eq!(words("123 0x1f ٣ab"), owned(&[]));
        assert_eq!(words("日本語 über"), owned(&[("über", 1), ("日本語", 1)]));
    }

    #[test]
    fn the_cap_keeps_the_first_words() {
        let mut text = String::new();
        for n in 0..WORD_CAP + 10 {
            write!(text, "w{n:06} ").unwrap_or_else(|err| panic!("{err}"));
        }
        let set = scan(Rope::from_str(&text).slice(..));
        assert_eq!(set.len(), WORD_CAP);
        assert_eq!(set.count("w000000"), 1);
        assert_eq!(set.count(&format!("w{:06}", WORD_CAP - 1)), 1);
        assert_eq!(set.count(&format!("w{WORD_CAP:06}")), 0);
        let repeated = format!("{text} w000001");
        assert_eq!(
            scan(Rope::from_str(&repeated).slice(..)).count("w000001"),
            1
        );
    }

    #[test]
    fn candidates_rank_by_score_then_source() {
        let focused = scan(Rope::from_str("format formula zzz").slice(..));
        let other = scan(Rope::from_str("forward format").slice(..));
        let sources = [
            WordSource {
                words: &focused,
                detail: None,
            },
            WordSource {
                words: &other,
                detail: Some("b.md"),
            },
        ];
        let found = candidates(&sources, "form", &|_| false, 10);
        let shown: Vec<(&str, Option<&str>)> = found
            .iter()
            .map(|c| (c.word.as_str(), c.detail.as_deref()))
            .collect();
        assert_eq!(shown, [("format", None), ("formula", None)]);
        let all = candidates(&sources, "", &|word| word == "zzz", 10);
        let words: Vec<&str> = all.iter().map(|c| c.word.as_str()).collect();
        assert_eq!(words, ["format", "formula", "forward"]);
        assert_eq!(all[2].detail.as_deref(), Some("b.md"));
        assert_eq!(candidates(&sources, "", &|_| false, 1).len(), 1);
        assert_eq!(candidates(&sources, "", &|_| false, 0), []);
        assert_eq!(candidates(&sources, "qqq", &|_| false, 10), []);
    }

    proptest! {
        #[test]
        fn every_long_run_is_found_and_nothing_else(text in "[a-c1 ._é\n]{0,60}") {
            let mut expected: Vec<(String, u32)> = Vec::new();
            for run in text.split(|c: char| class_of(c) != Class::Word) {
                if run.chars().count() >= WORD_MIN && !run.starts_with(|c: char| c.is_numeric()) {
                    match expected.iter_mut().find(|(w, _)| w == run) {
                        Some((_, count)) => *count += 1,
                        None => expected.push((run.to_owned(), 1)),
                    }
                }
            }
            expected.sort();
            prop_assert_eq!(words(&text), expected);
        }
    }
}
