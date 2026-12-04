#[allow(dead_code)]
mod common;

use common::{char_byte_offsets, line_starts, text};
use proptest::prelude::*;
use querion_core::position::{
    Encoding, LineCol, PositionError, byte_to_char, char_to_byte, char_to_line_col,
    encoded_to_line_col, line_col_to_char, line_col_to_encoded, line_content_len,
};

fn model_line_col(starts: &[usize], char_idx: usize) -> LineCol {
    let line = starts.partition_point(|&start| start <= char_idx) - 1;
    LineCol::new(line, char_idx - starts[line])
}

fn units(text: &str, encoding: Encoding) -> usize {
    match encoding {
        Encoding::Utf8 => text.len(),
        Encoding::Utf16 => text.encode_utf16().count(),
        Encoding::Utf32 => text.chars().count(),
    }
}

proptest! {
    #[test]
    fn char_line_col_round_trip((model, rope) in text()) {
        let slice = rope.slice(..);
        let starts = line_starts(&model);
        let len = model.chars().count();
        for idx in 0..=len {
            let expected = model_line_col(&starts, idx);
            prop_assert_eq!(char_to_line_col(slice, idx), Ok(expected));
            prop_assert_eq!(line_col_to_char(slice, expected), Ok(idx));
        }
        prop_assert_eq!(
            char_to_line_col(slice, len + 1),
            Err(PositionError::CharOutOfBounds { index: len + 1, len })
        );
    }

    #[test]
    fn lines_match_the_lsp_line_breaks((model, rope) in text()) {
        let slice = rope.slice(..);
        let starts = line_starts(&model);
        let chars: Vec<char> = model.chars().collect();
        prop_assert_eq!(rope.len_lines(), starts.len());
        for (line, &start) in starts.iter().enumerate() {
            prop_assert_eq!(line_col_to_char(slice, LineCol::new(line, 0)), Ok(start));
            let end = starts.get(line + 1).copied().unwrap_or(chars.len());
            let content: String = chars[start..end].iter().collect();
            let content_len = content.trim_end_matches('\n').trim_end_matches('\r').chars().count();
            prop_assert_eq!(line_content_len(slice, line), Ok(content_len));
            let past = if line + 1 == starts.len() { end - start + 1 } else { end - start };
            prop_assert_eq!(
                line_col_to_char(slice, LineCol::new(line, past)),
                Err(PositionError::ColOutOfBounds { line, col: past, len: end - start })
            );
        }
        prop_assert_eq!(
            line_content_len(slice, starts.len()),
            Err(PositionError::LineOutOfBounds { line: starts.len(), len: starts.len() })
        );
    }

    #[test]
    fn char_byte_round_trip((model, rope) in text()) {
        let slice = rope.slice(..);
        let offsets = char_byte_offsets(&model);
        for (idx, &byte) in offsets.iter().enumerate() {
            prop_assert_eq!(char_to_byte(slice, idx), Ok(byte));
            prop_assert_eq!(byte_to_char(slice, byte), Ok(idx));
        }
        for byte in (0..model.len()).filter(|&byte| !model.is_char_boundary(byte)) {
            prop_assert_eq!(
                byte_to_char(slice, byte),
                Err(PositionError::NotCharBoundary { offset: byte })
            );
        }
        prop_assert_eq!(
            byte_to_char(slice, model.len() + 1),
            Err(PositionError::ByteOutOfBounds { index: model.len() + 1, len: model.len() })
        );
    }

    #[test]
    fn encoded_columns_round_trip((model, rope) in text()) {
        let slice = rope.slice(..);
        let starts = line_starts(&model);
        let chars: Vec<char> = model.chars().collect();
        for encoding in [Encoding::Utf8, Encoding::Utf16, Encoding::Utf32] {
            for idx in 0..=chars.len() {
                let pos = model_line_col(&starts, idx);
                let prefix: String = chars[starts[pos.line]..idx].iter().collect();
                let col = units(&prefix, encoding);
                prop_assert_eq!(line_col_to_encoded(slice, pos, encoding), Ok(col));
                prop_assert_eq!(encoded_to_line_col(slice, pos.line, col, encoding), Ok(pos));
                let width = chars.get(idx).map_or(0, |ch| units(&ch.to_string(), encoding));
                for inner in 1..width {
                    prop_assert_eq!(
                        encoded_to_line_col(slice, pos.line, col + inner, encoding),
                        Err(PositionError::NotCharBoundary { offset: col + inner })
                    );
                }
            }
        }
    }

    #[test]
    fn clones_are_independent(
        (model, rope) in text(),
        (piece, _) in text(),
        seed in any::<usize>(),
    ) {
        let original = rope.clone();
        let mut edited = rope;
        let len = edited.len_chars();
        let at = seed % (len + 1);
        let removed_end = (at + seed % 7).min(len);
        edited.remove(at..removed_end);
        edited.insert(at, &piece);
        let offsets = char_byte_offsets(&model);
        let mut expected = model.clone();
        expected.replace_range(offsets[at]..offsets[removed_end], &piece);
        prop_assert_eq!(original.to_string(), model);
        prop_assert_eq!(edited.to_string(), expected);
    }
}
