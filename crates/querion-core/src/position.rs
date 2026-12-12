use std::error::Error;
use std::fmt;

use crate::text::RopeSlice;

/// Zero-based line and column; `col` counts chars from the line start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LineCol {
    pub line: usize,
    pub col: usize,
}

impl LineCol {
    #[must_use]
    pub const fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PositionError {
    CharOutOfBounds { index: usize, len: usize },
    ByteOutOfBounds { index: usize, len: usize },
    LineOutOfBounds { line: usize, len: usize },
    ColOutOfBounds { line: usize, col: usize, len: usize },
    NotCharBoundary { offset: usize },
}

impl fmt::Display for PositionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::CharOutOfBounds { index, len } => {
                write!(
                    f,
                    "char index {index} is past the end of the text ({len} chars)"
                )
            }
            Self::ByteOutOfBounds { index, len } => {
                write!(
                    f,
                    "byte offset {index} is past the end of the text ({len} bytes)"
                )
            }
            Self::LineOutOfBounds { line, len } => {
                write!(f, "line {line} does not exist (the text has {len} lines)")
            }
            Self::ColOutOfBounds { line, col, len } => {
                write!(
                    f,
                    "column {col} is past the end of line {line} ({len} units)"
                )
            }
            Self::NotCharBoundary { offset } => {
                write!(f, "offset {offset} falls inside a character")
            }
        }
    }
}

impl Error for PositionError {}

/// Total for `0..=len_chars`; the end of the text is a column on the last line.
///
/// # Errors
///
/// `CharOutOfBounds` past the end of the text.
pub fn char_to_line_col(text: RopeSlice<'_>, char_idx: usize) -> Result<LineCol, PositionError> {
    check_char(text, char_idx)?;
    let line = text.char_to_line(char_idx);
    Ok(LineCol::new(line, char_idx - text.line_to_char(line)))
}

/// `col` may point at the line break chars; `col == line length` only on
/// the last line, which has no break.
///
/// # Errors
///
/// `LineOutOfBounds` or `ColOutOfBounds`.
pub fn line_col_to_char(text: RopeSlice<'_>, pos: LineCol) -> Result<usize, PositionError> {
    check_line(text, pos.line)?;
    let len = text.line(pos.line).len_chars();
    if pos.col < len || (pos.col == len && is_last_line(text, pos.line)) {
        Ok(text.line_to_char(pos.line) + pos.col)
    } else {
        Err(PositionError::ColOutOfBounds {
            line: pos.line,
            col: pos.col,
            len,
        })
    }
}

/// Chars of the line without its `\n`, `\r\n` or `\r`.
///
/// # Errors
///
/// `LineOutOfBounds`.
pub fn line_content_len(text: RopeSlice<'_>, line: usize) -> Result<usize, PositionError> {
    check_line(text, line)?;
    let slice = text.line(line);
    let len = slice.len_chars();
    let char_back = |n: usize| len.checked_sub(n).map(|idx| slice.char(idx));
    let break_len = match (char_back(1), char_back(2)) {
        (Some('\n'), Some('\r')) => 2,
        (Some('\n' | '\r'), _) => 1,
        _ => 0,
    };
    Ok(len - break_len)
}

/// # Errors
///
/// `CharOutOfBounds` past the end of the text.
pub fn char_to_byte(text: RopeSlice<'_>, char_idx: usize) -> Result<usize, PositionError> {
    check_char(text, char_idx)?;
    Ok(text.char_to_byte(char_idx))
}

/// The bytes of chars of a text asked for in ascending order, each found
/// from the chunk of the one before, chars counted many at a time.
#[derive(Debug, Clone)]
pub struct CharBytes<'a> {
    text: RopeSlice<'a>,
    chunks: ropey::iter::Chunks<'a>,
    chunk: &'a str,
    /// Chars and bytes before `chunk`.
    char: usize,
    byte: usize,
    chunk_chars: usize,
}

impl<'a> CharBytes<'a> {
    #[must_use]
    pub fn new(text: RopeSlice<'a>) -> Self {
        let mut chunks = text.chunks();
        let chunk = chunks.next().unwrap_or_default();
        Self {
            text,
            chunks,
            chunk,
            char: 0,
            byte: 0,
            chunk_chars: str_indices::chars::count(chunk),
        }
    }

    /// The byte of `char`, the text's length past its end. A char before
    /// the one asked last is looked up in the rope's tree.
    pub fn byte(&mut self, char: usize) -> usize {
        if char < self.char {
            return self.text.char_to_byte(char);
        }
        while char >= self.char + self.chunk_chars {
            let Some(next) = self.chunks.next() else {
                return self.byte + self.chunk.len();
            };
            self.char += self.chunk_chars;
            self.byte += self.chunk.len();
            self.chunk = next;
            self.chunk_chars = str_indices::chars::count(next);
        }
        self.byte + str_indices::chars::to_byte_idx(self.chunk, char - self.char)
    }
}

/// # Errors
///
/// `ByteOutOfBounds` past the end, `NotCharBoundary` inside a multi-byte char.
pub fn byte_to_char(text: RopeSlice<'_>, byte_idx: usize) -> Result<usize, PositionError> {
    let len = text.len_bytes();
    if byte_idx > len {
        return Err(PositionError::ByteOutOfBounds {
            index: byte_idx,
            len,
        });
    }
    let char_idx = text.byte_to_char(byte_idx);
    if text.char_to_byte(char_idx) == byte_idx {
        Ok(char_idx)
    } else {
        Err(PositionError::NotCharBoundary { offset: byte_idx })
    }
}

fn is_last_line(text: RopeSlice<'_>, line: usize) -> bool {
    line + 1 == text.len_lines()
}

fn check_char(text: RopeSlice<'_>, char_idx: usize) -> Result<(), PositionError> {
    let len = text.len_chars();
    if char_idx > len {
        return Err(PositionError::CharOutOfBounds {
            index: char_idx,
            len,
        });
    }
    Ok(())
}

fn check_line(text: RopeSlice<'_>, line: usize) -> Result<(), PositionError> {
    let len = text.len_lines();
    if line >= len {
        return Err(PositionError::LineOutOfBounds { line, len });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::text::Rope;

    fn lc(line: usize, col: usize) -> LineCol {
        LineCol::new(line, col)
    }

    fn lines(text: &str) -> Vec<usize> {
        let rope = Rope::from_str(text);
        (0..rope.len_lines())
            .map(|line| line_content_len(rope.slice(..), line).unwrap())
            .collect()
    }

    #[test]
    fn empty_text_has_one_position() {
        let rope = Rope::new();
        let text = rope.slice(..);
        assert_eq!(char_to_line_col(text, 0), Ok(lc(0, 0)));
        assert_eq!(line_col_to_char(text, lc(0, 0)), Ok(0));
        assert_eq!(char_to_byte(text, 0), Ok(0));
        assert_eq!(byte_to_char(text, 0), Ok(0));
        assert_eq!(line_content_len(text, 0), Ok(0));
        assert_eq!(
            char_to_line_col(text, 1),
            Err(PositionError::CharOutOfBounds { index: 1, len: 0 })
        );
        assert_eq!(
            line_col_to_char(text, lc(0, 1)),
            Err(PositionError::ColOutOfBounds {
                line: 0,
                col: 1,
                len: 0
            })
        );
        assert_eq!(
            line_col_to_char(text, lc(1, 0)),
            Err(PositionError::LineOutOfBounds { line: 1, len: 1 })
        );
        assert_eq!(
            char_to_byte(text, 1),
            Err(PositionError::CharOutOfBounds { index: 1, len: 0 })
        );
        assert_eq!(
            byte_to_char(text, 1),
            Err(PositionError::ByteOutOfBounds { index: 1, len: 0 })
        );
        assert_eq!(
            line_content_len(text, 1),
            Err(PositionError::LineOutOfBounds { line: 1, len: 1 })
        );
    }

    #[test]
    fn lsp_line_breaks_split_lines() {
        assert_eq!(lines("a\nb"), [1, 1]);
        assert_eq!(lines("a\r\nb"), [1, 1]);
        assert_eq!(lines("a\rb"), [1, 1]);
        assert_eq!(lines("a\n"), [1, 0]);
        assert_eq!(lines("\r\n\r\n"), [0, 0, 0]);
        assert_eq!(lines("\n\r"), [0, 0, 0]);
    }

    #[test]
    fn other_unicode_breaks_stay_in_the_line() {
        for text in ["a\u{85}b", "a\u{2028}b", "a\u{2029}b", "a\u{b}b", "a\u{c}b"] {
            assert_eq!(lines(text), [3], "{text:?}");
        }
    }

    #[test]
    fn columns_reach_the_break_but_not_past_it() {
        let rope = Rope::from_str("ab\r\ncd");
        let text = rope.slice(..);
        assert_eq!(line_col_to_char(text, lc(0, 2)), Ok(2));
        assert_eq!(line_col_to_char(text, lc(0, 3)), Ok(3));
        assert_eq!(
            line_col_to_char(text, lc(0, 4)),
            Err(PositionError::ColOutOfBounds {
                line: 0,
                col: 4,
                len: 4
            })
        );
        assert_eq!(line_col_to_char(text, lc(1, 2)), Ok(6));
        assert_eq!(
            line_col_to_char(text, lc(1, 3)),
            Err(PositionError::ColOutOfBounds {
                line: 1,
                col: 3,
                len: 2
            })
        );
        assert_eq!(char_to_line_col(text, 3), Ok(lc(0, 3)));
        assert_eq!(char_to_line_col(text, 4), Ok(lc(1, 0)));
        assert_eq!(char_to_line_col(text, 6), Ok(lc(1, 2)));
    }

    #[test]
    fn trailing_break_ends_on_an_empty_last_line() {
        let rope = Rope::from_str("a\n");
        let text = rope.slice(..);
        assert_eq!(char_to_line_col(text, 2), Ok(lc(1, 0)));
        assert_eq!(line_col_to_char(text, lc(1, 0)), Ok(2));
        assert_eq!(
            line_col_to_char(text, lc(0, 2)),
            Err(PositionError::ColOutOfBounds {
                line: 0,
                col: 2,
                len: 2
            })
        );
    }

    #[test]
    fn byte_offsets() {
        let rope = Rope::from_str("aé𝄞");
        let text = rope.slice(..);
        assert_eq!(
            [0, 1, 2, 3].map(|c| char_to_byte(text, c)),
            [0, 1, 3, 7].map(Ok)
        );
        assert_eq!(byte_to_char(text, 3), Ok(2));
        assert_eq!(byte_to_char(text, text.len_bytes()), Ok(text.len_chars()));
        assert_eq!(
            byte_to_char(text, 2),
            Err(PositionError::NotCharBoundary { offset: 2 })
        );
        assert_eq!(
            byte_to_char(text, 8),
            Err(PositionError::ByteOutOfBounds { index: 8, len: 7 })
        );
        assert_eq!(
            char_to_byte(text, 4),
            Err(PositionError::CharOutOfBounds { index: 4, len: 3 })
        );
    }

    #[test]
    fn sub_slices_count_from_their_own_start() {
        let rope = Rope::from_str("ab\ncd\nef");
        let text = rope.slice(4..);
        assert_eq!(char_to_line_col(text, 0), Ok(lc(0, 0)));
        assert_eq!(char_to_line_col(text, 2), Ok(lc(1, 0)));
        assert_eq!(line_col_to_char(text, lc(1, 2)), Ok(4));
    }

    #[test]
    fn errors_describe_the_fact() {
        let messages = [
            PositionError::CharOutOfBounds { index: 5, len: 3 }.to_string(),
            PositionError::ByteOutOfBounds { index: 9, len: 7 }.to_string(),
            PositionError::LineOutOfBounds { line: 4, len: 2 }.to_string(),
            PositionError::ColOutOfBounds {
                line: 1,
                col: 8,
                len: 3,
            }
            .to_string(),
            PositionError::NotCharBoundary { offset: 2 }.to_string(),
        ];
        assert_eq!(
            messages,
            [
                "char index 5 is past the end of the text (3 chars)",
                "byte offset 9 is past the end of the text (7 bytes)",
                "line 4 does not exist (the text has 2 lines)",
                "column 8 is past the end of line 1 (3 units)",
                "offset 2 falls inside a character",
            ]
        );
    }

    proptest::proptest! {
        #[test]
        fn char_bytes_equal_the_ropes_own(
            text in "[aж日🦀\r\n\u{301}]{0,400}",
            mut chars in proptest::collection::vec(0_usize..420, 0..40),
            back in 0_usize..420,
            skip in 0_usize..60,
        ) {
            let rope = Rope::from_str(&text);
            let slice = rope.slice(skip.min(rope.len_chars())..);
            let len = slice.len_chars();
            chars.sort_unstable();
            let mut bytes = CharBytes::new(slice);
            for &char in &chars {
                let want = slice.char_to_byte(char.min(len));
                proptest::prop_assert_eq!(bytes.byte(char), want, "char {}", char);
            }
            proptest::prop_assert_eq!(bytes.byte(back), slice.char_to_byte(back.min(len)));
        }
    }
}
