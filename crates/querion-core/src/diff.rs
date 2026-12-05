//! The change from one text to another as small edits, so selections
//! and marks stay on the text they were on and undo takes back little.

use std::ops;
use std::time::{Duration, Instant};

use similar::{Algorithm, DiffTag, TextDiff};

use crate::change::{ChangeSet, Edit};

/// A changed run of lines longer than this, before or after, is
/// replaced whole instead of diffed by chars.
pub const CHAR_DIFF_LINES: usize = 200;

/// The time a diff may take; past it the changed runs found so far are
/// replaced whole.
pub const DIFF_DEADLINE: Duration = Duration::from_millis(500);

/// The change from `old` to `new`: lines compared first, then the chars
/// inside each changed run of at most `CHAR_DIFF_LINES` lines. Identity
/// for equal texts.
#[must_use]
pub fn diff(old: &str, new: &str) -> ChangeSet {
    let deadline = Instant::now() + DIFF_DEADLINE;
    let lines = TextDiff::configure()
        .algorithm(Algorithm::Myers)
        .deadline(deadline)
        .diff_lines(old, new);
    let (old_lines, new_lines) = (lines.old_lookup(), lines.new_lookup());
    let starts = char_starts(lines.iter_old_slices(), lines.old_len());
    let at = starts[lines.old_len()];
    let mut edits = Vec::new();
    for op in lines.ops() {
        let (tag, old_range, new_range) = op.as_tag_tuple();
        if tag == DiffTag::Equal {
            continue;
        }
        let from = starts[old_range.start];
        let to = starts[old_range.end];
        let inserted = concat(new_lines, new_range.clone());
        let short = old_range.len().max(new_range.len()) <= CHAR_DIFF_LINES;
        if tag == DiffTag::Replace && short {
            let removed = concat(old_lines, old_range);
            edits.extend(char_edits(&removed, &inserted, from, deadline));
        } else {
            edits.push(Edit::replace(from, to, inserted));
        }
    }
    ChangeSet::from_edits(at, edits).unwrap_or_else(|_| unreachable!("diff edits are in order"))
}

/// The char offset of each slice and of the end.
fn char_starts<'a>(slices: impl Iterator<Item = &'a str>, len: usize) -> Vec<usize> {
    let mut at = 0;
    let mut starts = Vec::with_capacity(len + 1);
    starts.push(0);
    for slice in slices {
        at += slice.chars().count();
        starts.push(at);
    }
    starts
}

fn concat(slices: &impl ops::Index<usize, Output = str>, range: ops::Range<usize>) -> String {
    range.map(|index| &slices[index]).collect()
}

/// The edits turning `old`, which starts at char `offset`, into `new`.
fn char_edits(old: &str, new: &str, offset: usize, deadline: Instant) -> Vec<Edit> {
    let chars = TextDiff::configure()
        .algorithm(Algorithm::Myers)
        .deadline(deadline)
        .diff_chars(old, new);
    let new_chars = chars.new_lookup();
    chars
        .ops()
        .iter()
        .filter_map(|op| {
            let (tag, old_range, new_range) = op.as_tag_tuple();
            (tag != DiffTag::Equal).then(|| {
                Edit::replace(
                    offset + old_range.start,
                    offset + old_range.end,
                    concat(new_chars, new_range),
                )
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::change::Operation;
    use crate::text::Rope;

    fn applied(old: &str, new: &str) -> String {
        let mut rope = Rope::from_str(old);
        diff(old, new)
            .apply(&mut rope)
            .unwrap_or_else(|err| panic!("{err}"));
        rope.to_string()
    }

    /// The runs a change set deletes and inserts, as (position in the
    /// old text, deleted chars, inserted text).
    fn runs(old: &str, new: &str) -> Vec<(usize, usize, String)> {
        let mut out: Vec<(usize, usize, String)> = Vec::new();
        let mut pos = 0;
        let mut last_end = None;
        for op in diff(old, new).ops() {
            match op {
                Operation::Retain(n) => pos += n,
                Operation::Delete(n) => {
                    match out.last_mut() {
                        Some(run) if last_end == Some(pos) => run.1 += n,
                        _ => out.push((pos, n, String::new())),
                    }
                    pos += n;
                    last_end = Some(pos);
                }
                Operation::Insert(text) => {
                    match out.last_mut() {
                        Some(run) if last_end == Some(pos) => run.2.push_str(text),
                        _ => out.push((pos, 0, text.to_owned())),
                    }
                    last_end = Some(pos);
                }
            }
        }
        out
    }

    fn assert_contiguous(diff: &TextDiff<'_, '_, str>) -> Result<(), String> {
        let (mut old_at, mut new_at) = (0, 0);
        for op in diff.ops() {
            let (tag, old_range, new_range) = op.as_tag_tuple();
            if old_range.start != old_at || new_range.start != new_at {
                return Err(format!(
                    "{tag:?} {old_range:?} {new_range:?} after {old_at}, {new_at}"
                ));
            }
            (old_at, new_at) = (old_range.end, new_range.end);
        }
        if (old_at, new_at) == (diff.old_len(), diff.new_len()) {
            Ok(())
        } else {
            Err(format!("ops end at {old_at}, {new_at}"))
        }
    }

    fn assert_ops_contiguous(old: &str, new: &str) -> Result<(), String> {
        let mut config = TextDiff::configure();
        config.algorithm(Algorithm::Myers);
        assert_contiguous(&config.diff_lines(old, new))?;
        assert_contiguous(&config.diff_chars(old, new))?;
        assert_contiguous(&config.diff_words(old, new))
    }

    #[test]
    fn ops_start_where_the_op_before_ends() {
        for (old, new) in [
            (" \nb\n", "b\n\n\n\n\né\n \n a\né\nb\n"),
            ("é\n\n\né", "\n\n\néé"),
            ("a\naé", "\n\n"),
            ("\na ", "é\nbb\n"),
        ] {
            assert_eq!(
                assert_ops_contiguous(old, new),
                Ok(()),
                "{old:?} -> {new:?}"
            );
        }
    }

    #[test]
    fn equal_texts_give_identity() {
        assert!(diff("a\nb\n", "a\nb\n").is_identity());
        assert!(diff("", "").is_identity());
    }

    #[test]
    fn inserts_deletes_and_replaces_at_start_middle_and_end() {
        let old = "one\ntwo\nthree\n";
        for new in [
            "zero\none\ntwo\nthree\n",
            "one\ntwo\n2.5\nthree\n",
            "one\ntwo\nthree\nfour\n",
            "two\nthree\n",
            "one\nthree\n",
            "one\ntwo\n",
            "uno\ntwo\nthree\n",
            "one\ntwo\nthree",
            "",
        ] {
            assert_eq!(applied(old, new), new);
            assert_eq!(applied(new, old), old);
        }
        assert_eq!(runs(old, "one\n2\nthree\n"), [(4, 3, "2".to_owned())]);
        assert_eq!(runs("", "a\n"), [(0, 0, "a\n".to_owned())]);
        assert_eq!(runs("a\n", ""), [(0, 2, String::new())]);
    }

    #[test]
    fn a_change_inside_a_long_line_is_diffed_by_chars() {
        let old = format!("{}x{}\n", "a".repeat(500), "b".repeat(500));
        let new = format!("{}y{}\n", "a".repeat(500), "b".repeat(500));
        assert_eq!(runs(&old, &new), [(500, 1, "y".to_owned())]);
        assert_eq!(
            runs("fn a(){\n}\n", "fn a() {\n}\n"),
            [(6, 0, " ".to_owned())]
        );
    }

    #[test]
    fn crlf_lines_keep_their_breaks() {
        let old = "a = 1;\r\nb=2;\r\n";
        let new = "a = 1;\r\nb = 2;\r\n";
        assert_eq!(applied(old, new), new);
        assert_eq!(
            runs(old, new),
            [(9, 0, " ".to_owned()), (10, 0, " ".to_owned())]
        );
        assert_eq!(applied("a\r\nb\r\n", "a\nb\n"), "a\nb\n");
    }

    fn numbered(prefix: char, lines: usize) -> String {
        let mut text = String::new();
        for n in 0..lines {
            text.push(prefix);
            text.push_str(&n.to_string());
            text.push('\n');
        }
        text
    }

    #[test]
    fn a_run_over_the_line_limit_is_replaced_whole() {
        let old = numbered('x', CHAR_DIFF_LINES + 1);
        let new = numbered('y', CHAR_DIFF_LINES + 1);
        let found = runs(&old, &new);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, 0);
        assert_eq!(found[0].1, old.chars().count());
        assert_eq!(applied(&old, &new), new);
        let short = numbered('x', CHAR_DIFF_LINES);
        let changed = numbered('y', CHAR_DIFF_LINES);
        assert_eq!(runs(&short, &changed).len(), CHAR_DIFF_LINES);
    }

    #[test]
    fn non_ascii_text_counts_chars() {
        let old = "é = «a»;\n😀\n";
        let new = "é = «b»;\n😀 😀\n";
        assert_eq!(applied(old, new), new);
        assert_eq!(
            runs(old, new),
            [(5, 1, "b".to_owned()), (10, 0, " 😀".to_owned())]
        );
    }

    proptest! {
        #[test]
        fn ops_of_any_texts_are_contiguous(
            old in "[ab \\n\\ré]{0,40}",
            new in "[ab \\n\\ré]{0,40}",
        ) {
            prop_assert_eq!(assert_ops_contiguous(&old, &new), Ok(()));
        }

        #[test]
        fn old_with_the_changes_is_new(
            old in "[ab\\n\\ré]{0,40}",
            new in "[ab\\n\\ré]{0,40}",
        ) {
            prop_assert_eq!(applied(&old, &new), new);
        }

        #[test]
        fn small_edits_of_a_text_round_trip(
            lines in proptest::collection::vec("[a-c ]{0,6}", 1..30),
            at in 0usize..30,
            text in "[a-d\\n]{0,8}",
        ) {
            let old = lines.join("\n");
            let cut = old.char_indices().map(|(i, _)| i).nth(at).unwrap_or(old.len());
            let new = format!("{}{text}{}", &old[..cut], &old[cut..]);
            prop_assert_eq!(applied(&old, &new), new);
        }
    }
}
