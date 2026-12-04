use proptest::prelude::*;
use querion_core::{Edit, Rope};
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

/// Seeds for `edits_from`: chars skipped, chars deleted, text inserted.
pub(crate) type EditStep = (usize, usize, Option<String>);

pub(crate) fn edit_steps() -> impl Strategy<Value = Vec<EditStep>> {
    prop::collection::vec((0..6_usize, 0..5_usize, inserted()), 0..6)
}

/// Sorted, non-overlapping edits over a text of `len` chars; inserts may
/// share a point and may sit next to a delete.
pub(crate) fn edits_from(len: usize, steps: Vec<EditStep>) -> Vec<Edit> {
    let mut pos = 0;
    let mut edits = Vec::new();
    for (skip, deleted, text) in steps {
        let from = (pos + skip).min(len);
        let to = (from + deleted).min(len);
        edits.push(Edit { from, to, text });
        pos = to;
    }
    edits
}

pub(crate) fn edits(len: usize) -> impl Strategy<Value = Vec<Edit>> {
    edit_steps().prop_map(move |steps| edits_from(len, steps))
}

/// One step of a history test; seeds are reduced modulo what exists when
/// the step runs.
#[derive(Debug, Clone)]
pub(crate) enum HistoryOp {
    /// Edits made with the cursor where the last step left it, or moved to
    /// `cursor` first.
    Edit {
        steps: Vec<EditStep>,
        cursor: Option<usize>,
    },
    Undo,
    Redo,
    Jump(usize),
    Earlier(usize),
    Later(usize),
    Seal,
    Pause,
}

pub(crate) fn history_ops() -> impl Strategy<Value = Vec<HistoryOp>> {
    let op = prop_oneof![
        8 => (edit_steps(), prop::option::weighted(0.3, any::<usize>()))
            .prop_map(|(steps, cursor)| HistoryOp::Edit { steps, cursor }),
        3 => Just(HistoryOp::Undo),
        2 => Just(HistoryOp::Redo),
        2 => any::<usize>().prop_map(HistoryOp::Jump),
        1 => (0..4_usize).prop_map(HistoryOp::Earlier),
        1 => (0..4_usize).prop_map(HistoryOp::Later),
        2 => Just(HistoryOp::Seal),
        2 => Just(HistoryOp::Pause),
    ];
    prop::collection::vec(op, 0..40)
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
