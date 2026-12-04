//! Indentation of new lines: the document's indent unit, detected from
//! its text, the line break `ret` and `o` insert, indented from the
//! syntax tree or copied from the cursor's line, and the indent step
//! `tab` inserts in insert mode.

use std::ops::Range;

use querion_core::grapheme::snap_to_grapheme_next;
use querion_core::{Edit, RopeSlice};
use unicode_width::UnicodeWidthChar;

use crate::command::Context;
use crate::commands;
use crate::cursor;
use crate::document::Document;
use crate::error::EditorError;
use crate::mode::Mode;
use crate::pairs;

/// Lines of a document looked at to detect its indent unit.
const DETECT_LINES: usize = 1000;

const SPACES: &str = "        ";

/// What one indentation level is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IndentUnit {
    Tab,
    /// 2, 4 or 8.
    Spaces(u8),
}

impl Default for IndentUnit {
    fn default() -> Self {
        Self::Spaces(4)
    }
}

impl IndentUnit {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tab => "\t",
            Self::Spaces(n) => &SPACES[..usize::from(n).min(SPACES.len())],
        }
    }

    /// From the first lines of `text`: tabs when most indented lines start
    /// with one, else the most common step between the leading spaces of a
    /// line and the line before among 2, 4 and 8 (4 on a tie with it, then
    /// 2); four spaces without indented lines.
    pub(crate) fn detect(text: RopeSlice<'_>) -> Self {
        let mut tabs: usize = 0;
        let mut spaced: usize = 0;
        let mut steps = [(4_u8, 0_usize), (2, 0), (8, 0)];
        let mut prev = 0;
        for line in text.lines().take(DETECT_LINES) {
            let content = line.chars().find(|&c| !matches!(c, ' ' | '\t'));
            if content.is_none_or(|c| matches!(c, '\n' | '\r')) {
                continue;
            }
            match line.chars().next() {
                Some('\t') => {
                    tabs += 1;
                    prev = 0;
                }
                Some(' ') => {
                    spaced += 1;
                    let width = line.chars().take_while(|&c| c == ' ').count();
                    let step = width.saturating_sub(prev);
                    if let Some(entry) = steps.iter_mut().find(|(n, _)| usize::from(*n) == step) {
                        entry.1 += 1;
                    }
                    prev = width;
                }
                _ => prev = 0,
            }
        }
        if tabs > spaced {
            return Self::Tab;
        }
        let mut best = steps[0];
        for entry in &steps[1..] {
            if entry.1 > best.1 {
                best = *entry;
            }
        }
        if best.1 == 0 {
            Self::default()
        } else {
            Self::Spaces(best.0)
        }
    }
}

/// The spaces and tabs a line starts with, up to the char `upto`.
pub(crate) fn leading_whitespace(text: RopeSlice<'_>, line: usize, upto: usize) -> String {
    let start = cursor::line_start(text, line);
    text.chars_at(start)
        .take(upto.saturating_sub(start))
        .take_while(|&c| matches!(c, ' ' | '\t'))
        .collect()
}

/// The edit a line break at `pos` makes and how many chars of its text
/// come before the cursor. The new line starts with the indentation the
/// syntax tree gives, else the cursor line's own up to the cursor; the
/// spaces and tabs right after `pos` are dropped. A closing delimiter
/// right after the cursor moves to a line of its own; without a tree,
/// one of `pairs` does when its opener is right before the cursor, and
/// the cursor's line goes one unit deeper. The edit stays inside `room`,
/// which holds `pos`, so breaks at other cursors keep theirs; a closer
/// at the end of `room` is left to the break there.
pub(crate) fn line_break(
    doc: &Document,
    pos: usize,
    room: Range<usize>,
    pairs: &[(char, char)],
) -> (Edit, usize) {
    let text = doc.text().slice(..);
    let ending = doc.line_ending().as_str();
    let mut end = pos;
    while end < room.end && matches!(text.char(end), ' ' | '\t') {
        end += 1;
    }
    let found = doc.syntax().and_then(|syntax| {
        querion_syntax::indent_for_newline(syntax, doc.text(), text.char_to_byte(pos))
    });
    let mut inserted = String::from(ending);
    let Some(indent) = found else {
        let line = cursor::line_of(text, pos);
        let base = leading_whitespace(text, line, pos);
        inserted.push_str(&base);
        let Some((start, end)) = pairs::between(text, pos, room, pairs) else {
            let before = inserted.chars().count();
            return (Edit::replace(pos, end, inserted), before);
        };
        inserted.push_str(doc.indent_unit().as_str());
        let before = inserted.chars().count();
        inserted.push_str(ending);
        inserted.push_str(&base);
        return (Edit::replace(start, end, inserted), before);
    };
    let base = leading_whitespace(text, indent.base_line, usize::MAX);
    inserted.push_str(&base);
    for _ in 0..indent.levels {
        inserted.push_str(doc.indent_unit().as_str());
    }
    let before = inserted.chars().count();
    if indent.closing_on_next && end < room.end {
        inserted.push_str(ending);
        inserted.push_str(&base);
    }
    (Edit::replace(pos, end, inserted), before)
}

/// The display column of `pos` in its line, tabs stopping at multiples
/// of `tab`.
fn column(text: RopeSlice<'_>, pos: usize, tab: usize) -> usize {
    let start = cursor::line_start(text, cursor::line_of(text, pos));
    text.chars_at(start)
        .take(pos - start)
        .fold(0, |col, c| match c {
            '\t' => col + tab - col % tab,
            _ => col + c.width().unwrap_or(0),
        })
}

/// What `tab` inserts at `pos`: a tab, or the spaces up to the next
/// multiple of the unit's width.
fn tab_step(unit: IndentUnit, text: RopeSlice<'_>, pos: usize, tab: usize) -> &'static str {
    match unit {
        IndentUnit::Tab => "\t",
        IndentUnit::Spaces(n) => {
            let n = usize::from(n).clamp(1, SPACES.len());
            &SPACES[..n - column(text, pos, tab.max(1)) % n]
        }
    }
}

/// Inserts one indent step at each cursor in insert mode, typed text
/// that undo takes back with the typing around it.
pub(crate) fn insert_tab(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    if ctx.mode() != Mode::Insert {
        return Ok(());
    }
    ctx.check_writable()?;
    let unit = ctx.document().indent_unit();
    let tab = ctx.tab_width();
    let tx = commands::cursor_transaction(ctx.text().slice(..), ctx.selection(), |text, pos| {
        Edit::insert(pos, tab_step(unit, text, pos, tab))
    })?;
    ctx.apply(&tx)?;
    commands::settle_cursors(ctx, snap_to_grapheme_next)
}

#[cfg(test)]
mod tests {
    use querion_core::Rope;

    use super::*;

    fn detect(text: &str) -> IndentUnit {
        IndentUnit::detect(Rope::from_str(text).slice(..))
    }

    fn step(unit: IndentUnit, line: &str) -> &'static str {
        let text = Rope::from_str(line);
        tab_step(unit, text.slice(..), line.chars().count(), 4)
    }

    #[test]
    fn tab_steps_to_the_next_stop() {
        assert_eq!(step(IndentUnit::Tab, "ab"), "\t");
        assert_eq!(step(IndentUnit::Spaces(4), ""), "    ");
        assert_eq!(step(IndentUnit::Spaces(4), "ab"), "  ");
        assert_eq!(step(IndentUnit::Spaces(4), "abcd"), "    ");
        assert_eq!(step(IndentUnit::Spaces(4), "\t"), "    ");
        assert_eq!(step(IndentUnit::Spaces(4), "a\tb"), "   ");
        assert_eq!(step(IndentUnit::Spaces(2), ""), "  ");
        assert_eq!(step(IndentUnit::Spaces(8), "abc"), "     ");
        assert_eq!(step(IndentUnit::Spaces(4), "x\nab"), "  ");
        assert_eq!(step(IndentUnit::Spaces(4), "字"), "  ");
        assert_eq!(step(IndentUnit::Spaces(4), "e\u{301}"), "   ");
    }

    #[test]
    fn units_as_text() {
        assert_eq!(IndentUnit::Tab.as_str(), "\t");
        assert_eq!(IndentUnit::Spaces(2).as_str(), "  ");
        assert_eq!(IndentUnit::default().as_str(), "    ");
        assert_eq!(IndentUnit::Spaces(8).as_str(), "        ");
    }

    #[test]
    fn detects_tabs_and_space_steps() {
        assert_eq!(detect("a {\n\tb\n\t\tc\n}\n"), IndentUnit::Tab);
        assert_eq!(detect("a {\n  b {\n    c\n  }\n}\n"), IndentUnit::Spaces(2));
        assert_eq!(
            detect("a {\n    b {\n        c\n    }\n}\n"),
            IndentUnit::Spaces(4)
        );
        assert_eq!(detect("a\n        b\n"), IndentUnit::Spaces(8));
        assert_eq!(detect("a\nb\n"), IndentUnit::default());
        assert_eq!(detect(""), IndentUnit::default());
        assert_eq!(detect("a\n   b\n"), IndentUnit::default());
        assert_eq!(
            detect("a\n  b\n\n    \n  c\n    d\n"),
            IndentUnit::Spaces(2)
        );
        assert_eq!(detect("a\n  b\na\n    b\n"), IndentUnit::Spaces(4));
    }

    #[test]
    fn mixed_files_follow_the_majority() {
        assert_eq!(detect("a\n\tb\n\tc\n    d\n"), IndentUnit::Tab);
        assert_eq!(detect("a\n\tb\n    c\n    d\n"), IndentUnit::Spaces(4));
        assert_eq!(detect("a\n\tb\n    c\n"), IndentUnit::Spaces(4));
    }

    #[test]
    fn only_the_first_lines_count() {
        let text = format!("{}\tb\n\tc\n", "a\n  b\n".repeat(DETECT_LINES / 2));
        assert_eq!(detect(&text), IndentUnit::Spaces(2));
    }
}
