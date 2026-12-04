use querion_core::position::{Encoding, LineCol};
use querion_core::{ChangeSet, Operation, Rope, RopeSlice};

/// One change for a language server: the text from `start` to `end`
/// replaced by `text`, columns in code units of the synced encoding. In a
/// list each change is in the text the earlier ones left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextChange {
    pub start: LineCol,
    pub end: LineCol,
    pub text: String,
}

/// A document kept in step with a language server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Synced {
    pub(crate) encoding: Encoding,
    /// The changes since the last `DidChange`.
    pub(crate) pending: Vec<TextChange>,
}

/// One change per run of deletes and inserts between retains, last run
/// first, so each one's positions in `before` are still right in the
/// text the earlier ones left.
pub(crate) fn text_changes(
    changes: &ChangeSet,
    before: &Rope,
    encoding: Encoding,
) -> Vec<TextChange> {
    let text = before.slice(..);
    let mut out = Vec::new();
    let mut pos = 0;
    let mut run: Option<(usize, usize, String)> = None;
    let close = |run: Option<(usize, usize, String)>, out: &mut Vec<TextChange>| {
        if let Some((start, end, inserted)) = run {
            out.push(TextChange {
                start: position(text, start, encoding),
                end: position(text, end, encoding),
                text: inserted,
            });
        }
    };
    for op in changes.ops() {
        match op {
            Operation::Retain(n) => {
                close(run.take(), &mut out);
                pos += n;
            }
            Operation::Delete(n) => {
                run.get_or_insert_with(|| (pos, pos, String::new())).1 += n;
                pos += n;
            }
            Operation::Insert(inserted) => run
                .get_or_insert_with(|| (pos, pos, String::new()))
                .2
                .push_str(inserted),
        }
    }
    close(run, &mut out);
    out.reverse();
    out
}

/// The line of `char_idx` and its column in units of `encoding`.
pub(crate) fn position(text: RopeSlice<'_>, char_idx: usize, encoding: Encoding) -> LineCol {
    let line = text.char_to_line(char_idx);
    let start = text.line_to_char(line);
    let col = match encoding {
        Encoding::Utf8 => text.char_to_byte(char_idx) - text.char_to_byte(start),
        Encoding::Utf16 => text.char_to_utf16_cu(char_idx) - text.char_to_utf16_cu(start),
        Encoding::Utf32 => char_idx - start,
    };
    LineCol::new(line, col)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use querion_core::Edit;

    use super::*;

    fn changes_of(before: &str, edits: Vec<Edit>, encoding: Encoding) -> Vec<TextChange> {
        let rope = Rope::from_str(before);
        let changes =
            ChangeSet::from_edits(rope.len_chars(), edits).unwrap_or_else(|err| panic!("{err}"));
        text_changes(&changes, &rope, encoding)
    }

    fn change(start: (usize, usize), end: (usize, usize), text: &str) -> TextChange {
        TextChange {
            start: LineCol::new(start.0, start.1),
            end: LineCol::new(end.0, end.1),
            text: text.to_owned(),
        }
    }

    /// Where a server puts `(line, col)`: lines break at `\n`, `\r\n` and
    /// `\r`, columns count units of `encoding`.
    fn offset(text: &str, pos: LineCol, encoding: Encoding) -> usize {
        let bytes = text.as_bytes();
        let mut line_start = 0;
        let mut line = 0;
        let mut i = 0;
        while line < pos.line {
            match bytes.get(i) {
                Some(b'\r') if bytes.get(i + 1) == Some(&b'\n') => {
                    i += 2;
                    line += 1;
                    line_start = i;
                }
                Some(b'\n' | b'\r') => {
                    i += 1;
                    line += 1;
                    line_start = i;
                }
                Some(_) => i += 1,
                None => panic!("line {} past the end of {text:?}", pos.line),
            }
        }
        let mut units = 0;
        let mut at = line_start;
        for c in text[line_start..].chars() {
            if units >= pos.col {
                break;
            }
            units += match encoding {
                Encoding::Utf8 => c.len_utf8(),
                Encoding::Utf16 => c.len_utf16(),
                Encoding::Utf32 => 1,
            };
            at += c.len_utf8();
        }
        assert_eq!(units, pos.col, "column inside a char in {text:?}");
        at
    }

    fn apply(text: &str, changes: &[TextChange], encoding: Encoding) -> String {
        let mut text = text.to_owned();
        for change in changes {
            let start = offset(&text, change.start, encoding);
            let end = offset(&text, change.end, encoding);
            text.replace_range(start..end, &change.text);
        }
        text
    }

    #[test]
    fn one_insert() {
        assert_eq!(
            changes_of("ab\ncd", vec![Edit::insert(4, "xy")], Encoding::Utf16),
            [change((1, 1), (1, 1), "xy")]
        );
    }

    #[test]
    fn runs_come_last_first_with_replacements_joined() {
        assert_eq!(
            changes_of(
                "abc\ndef",
                vec![Edit::replace(0, 1, "X"), Edit::delete(5, 7)],
                Encoding::Utf8
            ),
            [change((1, 1), (1, 3), ""), change((0, 0), (0, 1), "X")]
        );
        assert_eq!(changes_of("abc", Vec::new(), Encoding::Utf8), []);
    }

    #[test]
    fn columns_count_units_of_the_encoding() {
        let text = "é😀x";
        let edits = || vec![Edit::insert(2, "!")];
        assert_eq!(
            changes_of(text, edits(), Encoding::Utf8),
            [change((0, 6), (0, 6), "!")]
        );
        assert_eq!(
            changes_of(text, edits(), Encoding::Utf16),
            [change((0, 3), (0, 3), "!")]
        );
        assert_eq!(
            changes_of(text, edits(), Encoding::Utf32),
            [change((0, 2), (0, 2), "!")]
        );
    }

    #[test]
    fn crlf_and_lone_cr_break_lines() {
        assert_eq!(
            changes_of("a\r\nb\rc", vec![Edit::insert(5, "y")], Encoding::Utf16),
            [change((2, 0), (2, 0), "y")]
        );
        assert_eq!(
            changes_of("a\r\nb", vec![Edit::delete(1, 3)], Encoding::Utf16),
            [change((0, 1), (1, 0), "")]
        );
    }

    fn edits_strategy() -> impl Strategy<Value = (String, Vec<(usize, usize, String)>)> {
        let text = "[ab\\r\\né😀]{0,24}";
        (
            text,
            proptest::collection::vec((0usize..30, 0usize..4, "[xy\\r\\n😀]{0,3}"), 0..5),
        )
    }

    proptest! {
        #[test]
        fn applying_the_changes_in_order_gives_the_new_text(
            (before, raw) in edits_strategy(),
            encoding in prop_oneof![Just(Encoding::Utf8), Just(Encoding::Utf16), Just(Encoding::Utf32)],
        ) {
            let rope = Rope::from_str(&before);
            let len = rope.len_chars();
            let mut edits: Vec<Edit> = Vec::new();
            let mut taken = 0;
            let mut starts: Vec<(usize, usize, String)> = raw
                .into_iter()
                .map(|(at, n, text)| (at.min(len), n, text))
                .collect();
            starts.sort_by_key(|edit| edit.0);
            for (at, n, text) in starts {
                if at < taken {
                    continue;
                }
                let end = (at + n).min(len);
                edits.push(Edit::replace(at, end, text));
                taken = end.max(at + 1);
            }
            let Ok(changes) = ChangeSet::from_edits(len, edits) else {
                return Ok(());
            };
            let mut after = rope.clone();
            prop_assert!(changes.apply(&mut after).is_ok());
            let list = text_changes(&changes, &rope, encoding);
            prop_assert_eq!(apply(&before, &list, encoding), after.to_string());
        }
    }
}
