use std::ops::Range;

use glyph_core::RopeSlice;
use glyph_render::{ShapedLine, TextSystem};

/// The text lines of one frame in screen order, as `(line index, text)`,
/// kept in one buffer reused across frames.
#[derive(Debug, Default)]
pub struct Lines {
    buffer: String,
    entries: Vec<(usize, Range<usize>)>,
}

impl Lines {
    pub fn push(&mut self, index: usize, text: &str) {
        let start = self.buffer.len();
        self.buffer.push_str(text);
        self.entries.push((index, start..self.buffer.len()));
    }

    pub fn push_rope(&mut self, index: usize, text: RopeSlice<'_>) {
        let start = self.buffer.len();
        for chunk in text.chunks() {
            self.buffer.push_str(chunk);
        }
        self.entries.push((index, start..self.buffer.len()));
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (usize, &str)> + '_ {
        self.entries
            .iter()
            .map(|(index, range)| (*index, &self.buffer[range.clone()]))
    }

    pub(crate) fn clear(&mut self) {
        self.buffer.clear();
        self.entries.clear();
    }
}

/// One component's lines of the frame, shaped.
#[derive(Debug, Clone)]
pub struct Shaped<'a> {
    text: &'a TextSystem,
    range: Range<usize>,
}

impl<'a> Shaped<'a> {
    pub(crate) const fn new(text: &'a TextSystem, range: Range<usize>) -> Self {
        Self { text, range }
    }

    /// The component's lines among the frame's shaped lines, for a
    /// `TextRun`.
    #[must_use]
    pub fn lines(&self) -> Range<usize> {
        self.range.clone()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.range.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.range.is_empty()
    }

    /// The component's `n`th line.
    #[must_use]
    pub fn get(&self, n: usize) -> Option<ShapedLine<'a>> {
        if n < self.len() {
            self.text.visible_line(self.range.start + n)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use glyph_core::Rope;

    use super::*;

    #[test]
    fn lines_keep_order_and_reuse_the_buffer() {
        let mut lines = Lines::default();
        let rope = Rope::from_str("one\ntwo");
        lines.push(4, "abc");
        lines.push_rope(0, rope.slice(..3));
        lines.push(9, "");
        assert_eq!(lines.len(), 3);
        let all: Vec<(usize, &str)> = lines.iter().collect();
        assert_eq!(all, [(4, "abc"), (0, "one"), (9, "")]);
        let capacity = lines.buffer.capacity();
        lines.clear();
        assert!(lines.is_empty());
        lines.push(1, "x");
        assert_eq!(lines.buffer.capacity(), capacity);
        assert_eq!(lines.iter().collect::<Vec<_>>(), [(1, "x")]);
    }
}
