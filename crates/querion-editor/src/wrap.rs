use std::collections::HashMap;
use std::fmt;
use std::hash::{DefaultHasher, Hasher};
use std::sync::{Arc, Mutex, PoisonError};

use querion_core::RopeSlice;
use querion_core::grapheme::next_grapheme_boundary;

/// Kerning and ligatures can make a shaped row a little wider than the
/// sum of its graphemes' advances.
const SLACK: f32 = 1.0;

/// Cached lines per view before the cache starts over.
const CACHE_LINES: usize = 8192;

/// A grapheme's advance in logical pixels, with the tab stop and the
/// cell a line break takes, as the binary's fonts lay them out.
#[derive(Clone)]
pub struct Measure {
    advance: Arc<dyn Fn(&str) -> f32 + Send + Sync>,
    tab: f32,
    cell: f32,
}

impl fmt::Debug for Measure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Measure")
            .field("tab", &self.tab)
            .field("cell", &self.cell)
            .finish_non_exhaustive()
    }
}

impl Measure {
    /// `advance` gives a grapheme's advance; a tab reaches the next
    /// multiple of `tab` from its row's start; a line break takes `cell`.
    pub fn new(advance: impl Fn(&str) -> f32 + Send + Sync + 'static, tab: f32, cell: f32) -> Self {
        Self {
            advance: Arc::new(advance),
            tab,
            cell,
        }
    }

    /// Every grapheme one `cell` wide, a tab stop every `tab_cells`.
    #[must_use]
    pub fn cells(cell: f32, tab_cells: u16) -> Self {
        Self::new(move |_| cell, cell * f32::from(tab_cells), cell)
    }

    /// The advance of `grapheme` starting `x` pixels into its row.
    pub(crate) fn width(&self, grapheme: &str, x: f32) -> f32 {
        if grapheme == "\t" {
            if self.tab > 0.0 {
                return self.tab - x.rem_euclid(self.tab);
            }
            return 0.0;
        }
        (self.advance)(grapheme).max(0.0)
    }
}

/// The graphemes of `line` with their char offsets and lengths.
fn graphemes(line: RopeSlice<'_>) -> impl Iterator<Item = (usize, usize, String)> + '_ {
    let len = line.len_chars();
    let mut at = 0;
    std::iter::from_fn(move || {
        if at >= len {
            return None;
        }
        let end = next_grapheme_boundary(line, at).max(at + 1);
        let text = String::from(line.slice(at..end));
        let item = (at, end - at, text);
        at = end;
        Some(item)
    })
}

fn is_blank(grapheme: &str) -> bool {
    grapheme == " " || grapheme == "\t"
}

/// The char offsets in `line`, a line without its break, where its rows
/// after the first start when it wraps at `width` pixels: after the last
/// space or tab on a row before the grapheme that would cross the edge,
/// else at that grapheme. The line break takes a cell after the last
/// grapheme on the last row, which breaks as if a grapheme stood there
/// but never leaves the break alone on a row. A row holds at least one
/// grapheme.
#[must_use]
pub(crate) fn breaks(line: RopeSlice<'_>, width: f32, measure: &Measure) -> Vec<usize> {
    let mut out = Vec::new();
    if width.is_nan() {
        return out;
    }
    let width = (width - SLACK).max(0.0);
    let mut row = 0;
    let mut x = 0.0;
    let mut blank: Option<(usize, f32)> = None;
    let mut last = 0;
    for (at, len, text) in graphemes(line) {
        let unit = |x: f32| measure.width(&text, x);
        let mut w = unit(x);
        if x + w > width && at > row {
            let (start, before) = match blank {
                Some((start, before)) if start > row => (start, before),
                _ => (at, x),
            };
            out.push(start);
            row = start;
            x -= before;
            blank = None;
            w = unit(x);
            if x + w > width && at > row {
                out.push(at);
                row = at;
                x = 0.0;
                w = unit(x);
            }
        }
        x += w;
        last = at;
        if is_blank(&text) {
            blank = Some((at + len, x));
        }
    }
    if x + measure.cell > width {
        let start = match blank {
            Some((start, _)) if start > row && start < line.len_chars() => Some(start),
            _ => (last > row).then_some(last),
        };
        out.extend(start);
    }
    out
}

/// The x of each char offset of `line` from `from` to `to`, from the
/// row's start at `from`; `to` past the line's end reads as its end.
pub(crate) fn x_at(line: RopeSlice<'_>, from: usize, to: usize, measure: &Measure) -> f32 {
    let mut x = 0.0;
    let to = to.min(line.len_chars());
    for (_, _, text) in graphemes(line.slice(from..to)) {
        x += measure.width(&text, x);
    }
    x
}

/// The char offset of the grapheme of `line` between `from` and `to`
/// that holds `x` pixels from the row's start at `from`; the last one
/// right of them, `to` when `to_end`.
pub(crate) fn offset_at(
    line: RopeSlice<'_>,
    (from, to): (usize, usize),
    x: f32,
    to_end: bool,
    measure: &Measure,
) -> usize {
    let mut left = 0.0;
    let mut last = from;
    for (at, _, text) in graphemes(line.slice(from..to.min(line.len_chars()))) {
        let w = measure.width(&text, left);
        if x < left + w {
            return from + at;
        }
        left += w;
        last = from + at;
    }
    if to_end { to } else { last }
}

/// A view's wraps by line text, for one width and one measure.
#[derive(Default)]
pub(crate) struct WrapCache {
    inner: Mutex<Inner>,
    #[cfg(test)]
    pub(crate) lookups: std::sync::atomic::AtomicUsize,
}

#[derive(Default)]
struct Inner {
    width: u32,
    measure: u64,
    lines: HashMap<(u64, usize), Arc<[usize]>>,
}

impl Clone for WrapCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl fmt::Debug for WrapCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WrapCache").finish_non_exhaustive()
    }
}

impl WrapCache {
    /// The breaks of `line`, a line without its break, at `width` with
    /// the measure of generation `measure`, computed once per line text.
    pub(crate) fn breaks(
        &self,
        line: RopeSlice<'_>,
        width: f32,
        (measure, generation): (&Measure, u64),
    ) -> Arc<[usize]> {
        #[cfg(test)]
        self.lookups
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut hasher = DefaultHasher::new();
        for chunk in line.chunks() {
            hasher.write(chunk.as_bytes());
        }
        let key = (hasher.finish(), line.len_bytes());
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if inner.width != width.to_bits() || inner.measure != generation {
            inner.width = width.to_bits();
            inner.measure = generation;
            inner.lines.clear();
        }
        if let Some(found) = inner.lines.get(&key) {
            return Arc::clone(found);
        }
        if inner.lines.len() >= CACHE_LINES {
            inner.lines.clear();
        }
        let found: Arc<[usize]> = breaks(line, width, measure).into();
        inner.lines.insert(key, Arc::clone(&found));
        found
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use querion_core::Rope;

    use super::*;

    fn at(text: &str, cells: usize) -> Vec<usize> {
        let rope = Rope::from_str(text);
        #[allow(clippy::cast_precision_loss)]
        let width = cells as f32 * 10.0 + SLACK;
        breaks(rope.slice(..), width, &Measure::cells(10.0, 4))
    }

    #[test]
    fn short_lines_do_not_wrap() {
        assert_eq!(at("", 5), Vec::<usize>::new());
        assert_eq!(at("abcd", 5), Vec::<usize>::new());
    }

    #[test]
    fn rows_break_after_the_last_space() {
        assert_eq!(at("aaa bbb ccc", 8), [8]);
        assert_eq!(at("aaa bbb ccc", 5), [4, 8]);
        assert_eq!(at("aa  bb", 3), [3, 4]);
    }

    #[test]
    fn long_tokens_break_at_any_grapheme() {
        assert_eq!(at("abcdefghij", 4), [4, 8]);
        assert_eq!(at("a bcdefghij", 4), [2, 6, 10]);
    }

    #[test]
    fn the_line_break_takes_a_cell() {
        assert_eq!(at("abcd", 4), [3]);
        assert_eq!(at("a", 1), Vec::<usize>::new());
        assert_eq!(at("ab cd", 5), [3]);
    }

    #[test]
    fn tabs_reach_the_next_stop_from_the_row_start() {
        assert_eq!(at("\tab", 7), Vec::<usize>::new());
        assert_eq!(at("\tabc", 7), [1]);
        assert_eq!(at("ab\tcd\tef", 8), [6]);
    }

    #[test]
    fn wide_graphemes_take_their_advance() {
        let measure = Measure::new(|g| if g == "日" { 20.0 } else { 10.0 }, 40.0, 10.0);
        let rope = Rope::from_str("a日日日");
        assert_eq!(breaks(rope.slice(..), 41.0, &measure), [2, 3]);
        let narrow = Rope::from_str("日日");
        assert_eq!(breaks(narrow.slice(..), 5.0, &measure), [1]);
    }

    #[test]
    fn clusters_stay_on_one_row() {
        let rope = Rope::from_str("ae\u{301}e\u{301}e\u{301}");
        let found = breaks(rope.slice(..), 21.0, &Measure::cells(10.0, 4));
        assert_eq!(found, [3, 5]);
        let spaced = Rope::from_str("a\u{301} b");
        assert_eq!(
            breaks(spaced.slice(..), 41.0, &Measure::cells(10.0, 4)),
            Vec::<usize>::new()
        );
    }

    #[test]
    fn xs_and_offsets_walk_a_row() {
        let rope = Rope::from_str("ab\tcdef");
        let line = rope.slice(..);
        let measure = Measure::cells(10.0, 4);
        assert!((x_at(line, 0, 3, &measure) - 40.0).abs() < f32::EPSILON);
        assert!((x_at(line, 3, 5, &measure) - 20.0).abs() < f32::EPSILON);
        assert_eq!(offset_at(line, (0, 7), 35.0, false, &measure), 2);
        assert_eq!(offset_at(line, (3, 7), 15.0, false, &measure), 4);
        assert_eq!(offset_at(line, (3, 5), 99.0, false, &measure), 4);
        assert_eq!(offset_at(line, (3, 7), 99.0, true, &measure), 7);
    }

    #[test]
    fn the_cache_keeps_wraps_per_text_and_starts_over_on_a_new_width() {
        let cache = WrapCache::default();
        let measure = Measure::cells(10.0, 4);
        let rope = Rope::from_str("aaa bbb");
        let line = rope.slice(..);
        assert_eq!(&*cache.breaks(line, 41.0, (&measure, 1)), [4]);
        assert_eq!(cache.breaks(line, 81.0, (&measure, 1)).len(), 0);
        assert_eq!(&*cache.breaks(line, 41.0, (&measure, 2)), [4]);
    }

    proptest! {
        #[test]
        fn rows_fit_and_cover_the_line(
            text in "[a b\t日]{0,60}",
            cells in 1usize..20,
        ) {
            let measure = Measure::new(|g| if g == "日" { 20.0 } else { 10.0 }, 40.0, 10.0);
            let rope = Rope::from_str(&text);
            let line = rope.slice(..);
            #[allow(clippy::cast_precision_loss)]
            let width = cells as f32 * 10.0 + SLACK;
            let found = breaks(line, width, &measure);
            let len = line.len_chars();
            let mut starts = vec![0];
            starts.extend(&found);
            prop_assert!(starts.windows(2).all(|pair| pair[0] < pair[1]));
            prop_assert!(found.iter().all(|&at| at < len));
            let mut ends = found.clone();
            ends.push(len);
            for (&start, &end) in starts.iter().zip(&ends) {
                let x = x_at(line, start, end, &measure);
                let one = end <= start + 1;
                prop_assert!(one || x <= width - SLACK, "{text:?} {start}..{end} {x}");
            }
        }
    }
}
