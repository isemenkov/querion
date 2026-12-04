use std::ops::Range;

use querion_core::RopeSlice;
use querion_render::{ColorSpan, ShapedLine, TextSystem};

/// The text lines of one frame in screen order, as `(line index, text,
/// color spans)`, kept in buffers reused across frames.
#[derive(Debug, Default)]
pub struct Lines {
    buffer: String,
    colors: Vec<ColorSpan>,
    entries: Vec<Entry>,
}

#[derive(Debug)]
struct Entry {
    index: usize,
    text: Range<usize>,
    colors: Range<usize>,
}

impl Lines {
    pub fn push(&mut self, index: usize, text: &str) {
        self.push_str_colored(index, text, []);
    }

    pub fn push_rope(&mut self, index: usize, text: RopeSlice<'_>) {
        self.push_colored(index, text, []);
    }

    /// A line with color spans in bytes of `text`.
    pub fn push_colored(
        &mut self,
        index: usize,
        text: RopeSlice<'_>,
        colors: impl IntoIterator<Item = ColorSpan>,
    ) {
        let start = self.buffer.len();
        for chunk in text.chunks() {
            self.buffer.push_str(chunk);
        }
        let first = self.colors.len();
        self.colors.extend(colors);
        self.finish(index, start, first);
    }

    /// A line with color spans in bytes of `text`.
    pub fn push_str_colored(
        &mut self,
        index: usize,
        text: &str,
        colors: impl IntoIterator<Item = ColorSpan>,
    ) {
        let start = self.buffer.len();
        self.buffer.push_str(text);
        let first = self.colors.len();
        self.colors.extend(colors);
        self.finish(index, start, first);
    }

    fn finish(&mut self, index: usize, start: usize, first: usize) {
        self.entries.push(Entry {
            index,
            text: start..self.buffer.len(),
            colors: first..self.colors.len(),
        });
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (usize, &str, &[ColorSpan])> + '_ {
        self.entries.iter().map(|entry| {
            (
                entry.index,
                &self.buffer[entry.text.clone()],
                &self.colors[entry.colors.clone()],
            )
        })
    }

    pub(crate) fn clear(&mut self) {
        self.buffer.clear();
        self.colors.clear();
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

    /// The lines `range` of the frame's shaped lines, part of this
    /// component's.
    pub(crate) fn part(&self, range: Range<usize>) -> Self {
        debug_assert!(range.start >= self.range.start && range.end <= self.range.end);
        Self::new(self.text, range)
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
    use querion_core::Rope;
    use querion_render::{Face, Rgba};

    use super::*;

    #[test]
    fn lines_keep_order_and_reuse_the_buffer() {
        let mut lines = Lines::default();
        let rope = Rope::from_str("one\ntwo");
        let red = ColorSpan {
            bytes: 0..2,
            color: Rgba::rgb(255, 0, 0),
            face: Face::Regular,
        };
        lines.push(4, "abc");
        lines.push_rope(0, rope.slice(..3));
        lines.push_colored(2, rope.slice(4..), [red.clone()]);
        lines.push(9, "");
        assert_eq!(lines.len(), 4);
        let all: Vec<(usize, &str, &[ColorSpan])> = lines.iter().collect();
        assert_eq!(
            all,
            [
                (4, "abc", &[][..]),
                (0, "one", &[]),
                (2, "two", std::slice::from_ref(&red)),
                (9, "", &[])
            ]
        );
        let capacity = (lines.buffer.capacity(), lines.colors.capacity());
        lines.clear();
        assert!(lines.is_empty());
        lines.push_colored(1, rope.slice(..1), [red.clone()]);
        assert_eq!((lines.buffer.capacity(), lines.colors.capacity()), capacity);
        assert_eq!(lines.iter().collect::<Vec<_>>(), [(1, "o", &[red][..])]);
    }
}
