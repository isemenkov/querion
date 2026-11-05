use std::ops::Range;

use glyph_core::RopeSlice;
use glyph_editor::{Diagnostic, Document, Severity};

/// Drawn in the severity's color on a line where a diagnostic starts.
pub(crate) const SIGN: &str = "●";

/// Between the sign column and the text.
const GAP: f32 = 4.0;

/// The sign column's width with its gap: one cell for a document with a
/// language server or diagnostics, none otherwise.
pub(crate) fn width(document: &Document, cell_width: f32) -> f32 {
    if document.has_language_server() || !document.diagnostics().is_empty() {
        cell_width + GAP
    } else {
        0.0
    }
}

/// The lines of `lines` where a diagnostic starts, each with the most
/// severe one starting there, in line order.
pub(crate) fn signs(
    text: RopeSlice<'_>,
    diagnostics: &[Diagnostic],
    lines: Range<usize>,
) -> Vec<(usize, Severity)> {
    let lines = lines.start..lines.end.min(text.len_lines());
    if lines.is_empty() {
        return Vec::new();
    }
    let from = text.line_to_char(lines.start);
    let to = if lines.end < text.len_lines() {
        text.line_to_char(lines.end)
    } else {
        text.len_chars() + 1
    };
    let first = diagnostics.partition_point(|item| item.start < from);
    let mut out: Vec<(usize, Severity)> = Vec::new();
    for item in diagnostics[first..]
        .iter()
        .take_while(|item| item.start < to)
    {
        let line = text.char_to_line(item.start);
        match out.last_mut() {
            Some((last, severity)) if *last == line => *severity = (*severity).min(item.severity),
            _ => out.push((line, item.severity)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use glyph_core::Rope;

    use super::*;

    fn item(start: usize, severity: Severity) -> Diagnostic {
        Diagnostic {
            start,
            end: start + 1,
            severity,
            message: String::new(),
            source: None,
            code: None,
        }
    }

    #[test]
    fn the_most_severe_start_per_line() {
        let rope = Rope::from_str("ab\ncd\nef\ngh");
        let items = [
            item(0, Severity::Hint),
            item(1, Severity::Warning),
            item(4, Severity::Info),
            item(6, Severity::Hint),
            item(7, Severity::Error),
            item(11, Severity::Warning),
        ];
        let text = rope.slice(..);
        assert_eq!(
            signs(text, &items, 0..4),
            [
                (0, Severity::Warning),
                (1, Severity::Info),
                (2, Severity::Error),
                (3, Severity::Warning)
            ]
        );
        assert_eq!(signs(text, &items, 1..2), [(1, Severity::Info)]);
        assert_eq!(signs(text, &items, 3..9), [(3, Severity::Warning)]);
        assert_eq!(signs(text, &items, 4..9), []);
        assert_eq!(signs(text, &[], 0..4), []);
    }
}
