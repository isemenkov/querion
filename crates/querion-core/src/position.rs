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

/// Code unit a column is counted in, as in LSP `PositionEncodingKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Encoding {
    Utf8,
    Utf16,
    Utf32,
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

/// Column of `pos` in code units of `encoding`, counted from the line start.
///
/// # Errors
///
/// As [`line_col_to_char`].
pub fn line_col_to_encoded(
    text: RopeSlice<'_>,
    pos: LineCol,
    encoding: Encoding,
) -> Result<usize, PositionError> {
    let char_idx = line_col_to_char(text, pos)?;
    let start = text.line_to_char(pos.line);
    Ok(units_before(text, char_idx, encoding) - units_before(text, start, encoding))
}

/// Inverse of [`line_col_to_encoded`]: `col` is in code units of `encoding`.
///
/// # Errors
///
/// `LineOutOfBounds`, `ColOutOfBounds`, or `NotCharBoundary` when `col`
/// falls inside a char (a UTF-8 continuation byte or a low surrogate).
pub fn encoded_to_line_col(
    text: RopeSlice<'_>,
    line: usize,
    col: usize,
    encoding: Encoding,
) -> Result<LineCol, PositionError> {
    check_line(text, line)?;
    let start = text.line_to_char(line);
    let end = start + text.line(line).len_chars();
    let start_units = units_before(text, start, encoding);
    let len = units_before(text, end, encoding) - start_units;
    if col > len || (col == len && !is_last_line(text, line)) {
        return Err(PositionError::ColOutOfBounds { line, col, len });
    }
    let target = start_units + col;
    let char_idx = char_at_units(text, target, encoding);
    if units_before(text, char_idx, encoding) == target {
        Ok(LineCol::new(line, char_idx - start))
    } else {
        Err(PositionError::NotCharBoundary { offset: col })
    }
}

/// The char at `line` and `col` code units of `encoding`, as language
/// servers mean it but forgiving: a line past the end is the end of the
/// text, a column past the line's end its end, a column inside a char
/// that char's start.
#[must_use]
pub fn clamped_char(text: RopeSlice<'_>, line: usize, col: usize, encoding: Encoding) -> usize {
    if line >= text.len_lines() {
        return text.len_chars();
    }
    let start = text.line_to_char(line);
    if col <= SCAN_UNITS {
        return start + scanned(text.line(line), col, encoding);
    }
    let end = start + line_content_len(text, line).unwrap_or_default();
    let units = units_before(text, start, encoding).saturating_add(col);
    char_at_units(text, units.min(units_before(text, end, encoding)), encoding)
}

/// Columns up to this many units are found by walking the line's chars,
/// which beats the rope's unit conversions on the short lines of code.
const SCAN_UNITS: usize = 256;

/// The chars of `line` before `col` units, stopping at its break and
/// before a char `col` falls inside.
fn scanned(line: RopeSlice<'_>, col: usize, encoding: Encoding) -> usize {
    let mut units = 0;
    let mut chars = 0;
    for c in line.chars() {
        if c == '\n' || c == '\r' {
            break;
        }
        let width = match encoding {
            Encoding::Utf8 => c.len_utf8(),
            Encoding::Utf16 => c.len_utf16(),
            Encoding::Utf32 => 1,
        };
        if units + width > col {
            break;
        }
        units += width;
        chars += 1;
    }
    chars
}

fn units_before(text: RopeSlice<'_>, char_idx: usize, encoding: Encoding) -> usize {
    match encoding {
        Encoding::Utf8 => text.char_to_byte(char_idx),
        Encoding::Utf16 => text.char_to_utf16_cu(char_idx),
        Encoding::Utf32 => char_idx,
    }
}

fn char_at_units(text: RopeSlice<'_>, units: usize, encoding: Encoding) -> usize {
    match encoding {
        Encoding::Utf8 => text.byte_to_char(units),
        Encoding::Utf16 => text.utf16_cu_to_char(units),
        Encoding::Utf32 => units,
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

    #[test]
    fn clamped_chars_forgive_positions_off_the_text() {
        let rope = crate::text::Rope::from_str("aé😀b\nxy\r\nz");
        let text = rope.slice(..);
        let at = |line, col, encoding| clamped_char(text, line, col, encoding);
        assert_eq!(at(0, 3, Encoding::Utf8), 2);
        assert_eq!(at(0, 4, Encoding::Utf8), 2);
        assert_eq!(at(0, 7, Encoding::Utf8), 3);
        assert_eq!(at(0, 3, Encoding::Utf16), 2);
        assert_eq!(at(0, 4, Encoding::Utf16), 3);
        assert_eq!(at(0, 2, Encoding::Utf32), 2);
        assert_eq!(at(0, 99, Encoding::Utf16), 4);
        assert_eq!(at(1, 9, Encoding::Utf32), 7);
        assert_eq!(at(2, 0, Encoding::Utf8), 9);
        assert_eq!(at(3, 0, Encoding::Utf8), rope.len_chars());
        assert_eq!(at(usize::MAX, 0, Encoding::Utf8), rope.len_chars());
        assert_eq!(at(0, usize::MAX, Encoding::Utf8), 4);
    }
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
    fn code_units_per_encoding() {
        let rope = Rope::from_str("𝄞é!");
        let text = rope.slice(..);
        let units = |col, encoding| line_col_to_encoded(text, lc(0, col), encoding).unwrap();
        assert_eq!([1, 2, 3].map(|col| units(col, Encoding::Utf8)), [4, 6, 7]);
        assert_eq!([1, 2, 3].map(|col| units(col, Encoding::Utf16)), [2, 3, 4]);
        assert_eq!([1, 2, 3].map(|col| units(col, Encoding::Utf32)), [1, 2, 3]);
        for (encoding, cols) in [
            (Encoding::Utf8, [0, 4, 6, 7]),
            (Encoding::Utf16, [0, 2, 3, 4]),
            (Encoding::Utf32, [0, 1, 2, 3]),
        ] {
            for (char_col, unit_col) in cols.into_iter().enumerate() {
                assert_eq!(
                    encoded_to_line_col(text, 0, unit_col, encoding),
                    Ok(lc(0, char_col))
                );
            }
        }
    }

    #[test]
    fn encoded_column_inside_a_char_is_an_error() {
        let rope = Rope::from_str("𝄞é\nx");
        let text = rope.slice(..);
        for col in 1..4 {
            assert_eq!(
                encoded_to_line_col(text, 0, col, Encoding::Utf8),
                Err(PositionError::NotCharBoundary { offset: col })
            );
        }
        assert_eq!(
            encoded_to_line_col(text, 0, 5, Encoding::Utf8),
            Err(PositionError::NotCharBoundary { offset: 5 })
        );
        assert_eq!(
            encoded_to_line_col(text, 0, 1, Encoding::Utf16),
            Err(PositionError::NotCharBoundary { offset: 1 })
        );
    }

    #[test]
    fn encoded_column_past_the_line_is_an_error() {
        let rope = Rope::from_str("é\nx");
        let text = rope.slice(..);
        assert_eq!(
            encoded_to_line_col(text, 0, 2, Encoding::Utf8),
            Ok(lc(0, 1))
        );
        assert_eq!(
            encoded_to_line_col(text, 0, 3, Encoding::Utf8),
            Err(PositionError::ColOutOfBounds {
                line: 0,
                col: 3,
                len: 3
            })
        );
        assert_eq!(
            encoded_to_line_col(text, 1, 1, Encoding::Utf16),
            Ok(lc(1, 1))
        );
        assert_eq!(
            encoded_to_line_col(text, 1, 2, Encoding::Utf32),
            Err(PositionError::ColOutOfBounds {
                line: 1,
                col: 2,
                len: 1
            })
        );
        assert_eq!(
            encoded_to_line_col(text, 2, 0, Encoding::Utf32),
            Err(PositionError::LineOutOfBounds { line: 2, len: 2 })
        );
        assert_eq!(
            line_col_to_encoded(text, lc(0, 3), Encoding::Utf8),
            Err(PositionError::ColOutOfBounds {
                line: 0,
                col: 3,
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
}
