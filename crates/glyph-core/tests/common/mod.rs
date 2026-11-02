use glyph_core::Rope;
use proptest::prelude::*;
use unicode_segmentation::UnicodeSegmentation;

fn piece() -> impl Strategy<Value = &'static str> {
    prop_oneof![
        8 => prop::sample::select(vec!["a", "b", "Z", " "]),
        3 => prop::sample::select(vec!["\n", "\r\n", "\r"]),
        2 => prop::sample::select(vec!["e\u{301}", "\u{301}", "\u{200d}"]),
        2 => prop::sample::select(vec!["👩\u{200d}💻", "🇺🇦", "🇺"]),
        2 => prop::sample::select(vec!["中", "𝄞", "é"]),
        1 => prop::sample::select(vec!["\u{915}\u{94d}\u{937}", "\u{94d}"]),
        1 => prop::sample::select(vec!["\u{85}", "\u{2028}", "\u{b}", "\u{c}"]),
    ]
}

/// A rope built by inserting pieces at random char positions, and the same
/// text as a `String`.
pub(crate) fn text() -> impl Strategy<Value = (String, Rope)> {
    prop::collection::vec((piece(), any::<usize>()), 0..48).prop_map(|edits| {
        let mut model = String::new();
        let mut rope = Rope::new();
        for (piece, seed) in edits {
            let at = seed % (rope.len_chars() + 1);
            model.insert_str(char_byte_offsets(&model)[at], piece);
            rope.insert(at, piece);
        }
        (model, rope)
    })
}

/// Byte offset of every char index, `0..=len_chars`.
pub(crate) fn char_byte_offsets(text: &str) -> Vec<usize> {
    text.char_indices()
        .map(|(byte, _)| byte)
        .chain([text.len()])
        .collect()
}

/// Char index where each line starts; lines end at `\n`, `\r\n` or `\r`.
pub(crate) fn line_starts(text: &str) -> Vec<usize> {
    let chars: Vec<char> = text.chars().collect();
    let mut starts = vec![0];
    for (idx, &ch) in chars.iter().enumerate() {
        let ends_line = ch == '\n' || (ch == '\r' && chars.get(idx + 1) != Some(&'\n'));
        if ends_line {
            starts.push(idx + 1);
        }
    }
    starts
}

/// Char indices of the extended grapheme cluster boundaries, `0` and
/// `len_chars` included.
pub(crate) fn grapheme_boundaries(text: &str) -> Vec<usize> {
    let offsets = char_byte_offsets(text);
    text.grapheme_indices(true)
        .map(|(byte, _)| byte)
        .chain([text.len()])
        .map(|byte| offsets.partition_point(|&offset| offset < byte))
        .collect()
}
