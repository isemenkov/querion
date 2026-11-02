use glyph_core::{Edit, Rope};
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

fn inserted() -> impl Strategy<Value = Option<String>> {
    prop::option::of(prop::collection::vec(piece(), 0..4).prop_map(|pieces| pieces.concat()))
}

/// Sorted, non-overlapping edits over a text of `len` chars; inserts may
/// share a point and may sit next to a delete.
pub(crate) fn edits(len: usize) -> impl Strategy<Value = Vec<Edit>> {
    prop::collection::vec((0..6_usize, 0..5_usize, inserted()), 0..6).prop_map(move |steps| {
        let mut pos = 0;
        let mut edits = Vec::new();
        for (skip, deleted, text) in steps {
            let from = (pos + skip).min(len);
            let to = (from + deleted).min(len);
            edits.push(Edit { from, to, text });
            pos = to;
        }
        edits
    })
}

/// A generated text and edits over it.
pub(crate) fn text_and_edits() -> impl Strategy<Value = (String, Rope, Vec<Edit>)> {
    text().prop_flat_map(|(model, rope)| {
        let len = rope.len_chars();
        (Just(model), Just(rope), edits(len))
    })
}

/// A generated text, edits over it and edits over the text after them.
pub(crate) fn text_and_two_edits() -> impl Strategy<Value = (String, Rope, Vec<Edit>, Vec<Edit>)> {
    text_and_edits().prop_flat_map(|(model, rope, first)| {
        let len = model_apply(&model, &first).chars().count();
        (Just(model), Just(rope), Just(first), edits(len))
    })
}

/// The edits applied to a `String` by byte offsets.
pub(crate) fn model_apply(text: &str, edits: &[Edit]) -> String {
    let offsets = char_byte_offsets(text);
    let mut out = String::new();
    let mut pos = 0;
    for edit in edits {
        out.push_str(&text[offsets[pos]..offsets[edit.from]]);
        out.push_str(edit.text.as_deref().unwrap_or_default());
        pos = edit.to;
    }
    out.push_str(&text[offsets[pos]..]);
    out
}
