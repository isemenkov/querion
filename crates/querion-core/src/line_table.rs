use std::ops;

use crate::text::RopeSlice;

/// One text line: char offsets of its start, content end and break end,
/// byte offsets of its start and content end, and its text without the
/// break when it lies in one chunk.
#[derive(Debug, Clone, Copy)]
pub struct LineSpan<'a> {
    pub start: usize,
    pub content_end: usize,
    pub end: usize,
    pub byte: usize,
    pub content_byte_end: usize,
    pub chunk: Option<&'a str>,
}

impl LineSpan<'_> {
    /// The chars of the line without its break.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.content_end - self.start
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.content_end == self.start
    }
}

/// The spans of a run of lines, walked with one rope iterator, so a
/// line's offsets cost no lookup in the rope's tree.
#[derive(Debug, Clone)]
pub struct LineTable<'a> {
    text: RopeSlice<'a>,
    first: usize,
    /// The char `first` starts at; the text's end past its last line.
    at: usize,
    spans: Vec<LineSpan<'a>>,
}

impl<'a> LineTable<'a> {
    /// The lines `lines` of `text`, cut to its line count.
    #[must_use]
    pub fn new(text: RopeSlice<'a>, lines: ops::Range<usize>) -> Self {
        let lines = lines.start..lines.end.min(text.len_lines());
        let first = lines.start;
        let at = if first < text.len_lines() {
            text.line_to_char(first)
        } else {
            text.len_chars()
        };
        let mut walk = Walk {
            text,
            spans: Vec::with_capacity(lines.len()),
            char: at,
            byte: 0,
            head: None,
            split: false,
            chars: 0,
            bytes: 0,
        };
        if !lines.is_empty() {
            walk.byte = text.line_to_byte(first);
            walk.run(lines.len());
        }
        Self {
            text,
            first,
            at,
            spans: walk.spans,
        }
    }

    /// The lines it holds.
    #[must_use]
    pub const fn lines(&self) -> ops::Range<usize> {
        self.first..self.first + self.spans.len()
    }

    #[must_use]
    pub fn get(&self, line: usize) -> Option<&LineSpan<'a>> {
        self.spans.get(line.checked_sub(self.first)?)
    }

    /// The span's text without its break.
    #[must_use]
    pub fn content(&self, span: &LineSpan<'a>) -> RopeSlice<'a> {
        span.chunk.map_or_else(
            || self.text.byte_slice(span.byte..span.content_byte_end),
            RopeSlice::from,
        )
    }

    /// The chars of the lines, from the first one's start to the last
    /// one's break end.
    #[must_use]
    pub fn chars(&self) -> (usize, usize) {
        (self.at, self.spans.last().map_or(self.at, |span| span.end))
    }

    /// The line holding `char`, from the table when it is in it.
    #[must_use]
    pub fn line_of(&self, char: usize) -> usize {
        let (from, to) = self.chars();
        if (from..to).contains(&char) {
            self.first + self.spans.partition_point(|span| span.start <= char) - 1
        } else {
            self.text.char_to_line(char)
        }
    }
}

/// Lines read from the rope's chunks in one pass; a line inside one
/// chunk borrows its text from it, one across chunks slices the rope.
struct Walk<'a> {
    text: RopeSlice<'a>,
    spans: Vec<LineSpan<'a>>,
    /// Where the current line starts.
    char: usize,
    byte: usize,
    /// The current line's content so far, while it lies in one chunk.
    head: Option<&'a str>,
    split: bool,
    chars: usize,
    bytes: usize,
}

impl<'a> Walk<'a> {
    fn run(&mut self, want: usize) {
        let (chunks, chunk_byte, _, _) = self.text.chunks_at_byte(self.byte);
        let mut skip = self.byte - chunk_byte;
        let mut after_cr = false;
        for chunk in chunks {
            let mut rest = chunk.get(skip..).unwrap_or_default();
            skip = 0;
            if after_cr {
                after_cr = false;
                if let Some(tail) = rest.strip_prefix('\n') {
                    self.push(2);
                    rest = tail;
                } else {
                    self.push(1);
                }
                if self.spans.len() == want {
                    return;
                }
            }
            while let Some(at) = memchr::memchr2(b'\n', b'\r', rest.as_bytes()) {
                self.extend(&rest[..at]);
                let tail = &rest[at + 1..];
                if rest.as_bytes()[at] == b'\n' {
                    self.push(1);
                    rest = tail;
                } else if tail.is_empty() {
                    after_cr = true;
                    rest = tail;
                    break;
                } else if let Some(tail) = tail.strip_prefix('\n') {
                    self.push(2);
                    rest = tail;
                } else {
                    self.push(1);
                    rest = tail;
                }
                if self.spans.len() == want {
                    return;
                }
            }
            self.extend(rest);
        }
        if after_cr {
            self.push(1);
        }
        if self.spans.len() < want {
            self.push(0);
        }
    }

    fn extend(&mut self, piece: &'a str) {
        if piece.is_empty() {
            return;
        }
        if self.head.is_none() && !self.split {
            self.head = Some(piece);
        } else {
            self.head = None;
            self.split = true;
        }
        self.chars += piece.chars().count();
        self.bytes += piece.len();
    }

    /// Ends the current line with a break of `break_len` ASCII chars.
    fn push(&mut self, break_len: usize) {
        let chunk = if self.split {
            None
        } else {
            Some(self.head.unwrap_or_default())
        };
        let content_end = self.char + self.chars;
        self.spans.push(LineSpan {
            start: self.char,
            content_end,
            end: content_end + break_len,
            byte: self.byte,
            content_byte_end: self.byte + self.bytes,
            chunk,
        });
        self.char = content_end + break_len;
        self.byte += self.bytes + break_len;
        self.head = None;
        self.split = false;
        self.chars = 0;
        self.bytes = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Rope;
    use crate::position::line_content_len;

    fn texts(alphabet: &[&str], max: usize) -> Vec<String> {
        let mut all = vec![String::new()];
        let mut last = vec![String::new()];
        for _ in 0..max {
            last = last
                .iter()
                .flat_map(|text| alphabet.iter().map(move |part| format!("{text}{part}")))
                .collect();
            all.extend(last.iter().cloned());
        }
        all
    }

    fn assert_table_matches_rope(text: &str, lines: ops::Range<usize>) {
        let rope = Rope::from_str(text);
        let text = rope.slice(..);
        let table = LineTable::new(text, lines.clone());
        assert_eq!(table.lines(), lines);
        for line in lines.clone() {
            let span = table.get(line).expect("a span per line");
            let start = text.line_to_char(line);
            let len = line_content_len(text, line).expect("a line");
            let end = if line + 1 < text.len_lines() {
                text.line_to_char(line + 1)
            } else {
                text.len_chars()
            };
            assert_eq!(
                (span.start, span.content_end, span.end, span.byte),
                (start, start + len, end, text.char_to_byte(start)),
                "{text:?} line {line}"
            );
            assert_eq!(span.len(), len);
            assert_eq!(table.content(span), text.slice(start..start + len));
            assert_eq!(span.content_byte_end, text.char_to_byte(start + len));
        }
        assert!(table.get(lines.end).is_none());
        for char in 0..=text.len_chars() {
            assert_eq!(
                table.line_of(char),
                text.char_to_line(char),
                "{text:?} {lines:?} char {char}"
            );
        }
    }

    #[test]
    fn line_table_equals_the_ropes_own_lookups() {
        for text in texts(&["a", "日", "👍", "\u{85}", "\r", "\n", "\r\n"], 4) {
            let count = Rope::from_str(&text).len_lines();
            for first in 0..=count {
                for last in first..=count {
                    assert_table_matches_rope(&text, first..last);
                }
            }
        }
    }

    #[test]
    fn line_table_equals_the_ropes_own_lookups_across_chunks() {
        let parts = ["a", "日", "👍", "\r", "\n", "\r\n"];
        let mut seed = 7_u64;
        let mut text = String::new();
        for _ in 0..30 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let len = usize::try_from(seed >> 54).expect("a short line");
            for i in 0..len {
                text.push_str(parts[(i + len) % 3]);
            }
            text.push_str(parts[3 + usize::try_from(seed >> 62).expect("a part") % 3]);
        }
        let rope = Rope::from_str(&text);
        assert!(rope.chunks().count() > 10);
        let count = rope.len_lines();
        for (first, last) in [(0, count), (3, 17), (count - 1, count), (count, count)] {
            assert_table_matches_rope(&text, first..last);
        }
    }

    #[test]
    fn line_breaks_at_chunk_edges_are_found() {
        let breaks = ["\n", "\r", "\r\n"];
        let mut text = String::new();
        for len in 0..120 {
            text.push_str(&"aж日".repeat(len % 7).chars().take(len).collect::<String>());
            text.push_str(&"x".repeat(len));
            text.push_str(breaks[len % 3]);
        }
        let rope = Rope::from_str(&text);
        let chunks: Vec<&str> = rope.chunks().collect();
        let edge = |found: fn(&str) -> bool| chunks.iter().filter(|chunk| found(chunk)).count();
        assert!(edge(|chunk| chunk.ends_with('\n')) > 0, "{chunks:?}");
        assert!(edge(|chunk| chunk.ends_with('\r')) > 0, "{chunks:?}");
        assert!(
            edge(|chunk| chunk.starts_with(['\n', '\r'])) > 0,
            "{chunks:?}"
        );
        let count = rope.len_lines();
        for (first, last) in [(0, count), (1, count - 1), (count / 2, count)] {
            assert_table_matches_rope(&text, first..last);
        }
    }

    #[test]
    fn a_line_in_one_chunk_borrows_its_text() {
        let rope = Rope::from_str("ab\n\ncd");
        let table = LineTable::new(rope.slice(..), 0..3);
        let spans: Vec<LineSpan<'_>> = (0..3)
            .map(|line| *table.get(line).expect("a span per line"))
            .collect();
        let chunks: Vec<Option<&str>> = spans.iter().map(|span| span.chunk).collect();
        assert_eq!(chunks, [Some("ab"), Some(""), Some("cd")]);
        let empty: Vec<bool> = spans.iter().map(LineSpan::is_empty).collect();
        assert_eq!(empty, [false, true, false]);
    }

    #[test]
    fn line_table_of_an_empty_run_spans_no_chars() {
        let rope = Rope::from_str("ab\ncd");
        let table = LineTable::new(rope.slice(..), 1..1);
        assert_eq!(table.chars(), (3, 3));
        let table = LineTable::new(rope.slice(..), 2..2);
        assert_eq!(table.chars(), (5, 5));
        let empty = Rope::from_str("");
        let table = LineTable::new(empty.slice(..), 0..1);
        assert_eq!(table.chars(), (0, 0));
        assert_eq!(table.line_of(0), 0);
    }
}
