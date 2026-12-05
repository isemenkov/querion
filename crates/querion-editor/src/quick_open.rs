//! The go-to-line picker and the file picker's query prefixes that
//! switch it to other pickers.

use querion_core::Selection;

use crate::cursor;
use crate::document::DocumentId;
use crate::editor::Editor;
use crate::jump::{Spot, Where};
use crate::mode::Mode;
use crate::picker::{
    Cell, CellStyle, Item, Items, Picker, PickerKind, Prefix, Target, split_prefix,
};

impl Editor {
    /// After a key: the go-to-line rows follow the query.
    pub(crate) fn refresh_live_query(&mut self) {
        let Some(picker) = &self.window.picker else {
            return;
        };
        if let PickerKind::Line { document } = *picker.kind() {
            self.refresh_line_picker(document);
        }
    }

    /// The go-to-line picker of the focused document, `query` typed, the
    /// caret at `cursor`.
    pub(crate) fn line_picker(&mut self, query: &str, cursor: usize) {
        let document = self.focused_view().document();
        let kind = PickerKind::Line { document };
        if self.open_picker(kind, Items::default(), false).is_none() {
            return;
        }
        if let Some(picker) = &mut self.window.picker {
            picker.set_query(query, cursor);
        }
        self.refresh_line_picker(document);
    }

    /// The go-to-line row for the query: `go to line <n>` or `go to line
    /// <n>, column <c>`, the line kept on the text; none, and what to type,
    /// for an empty query or one that is not a line.
    fn refresh_line_picker(&mut self, document: DocumentId) {
        let Some(doc) = self.documents.get(&document) else {
            return;
        };
        let Some(picker) = &self.window.picker else {
            return;
        };
        let text = doc.rope.slice(..);
        let lines = text.len_lines().max(1);
        let lines = if text.len_chars() > 0 && text.char(text.len_chars() - 1) == '\n' {
            lines - 1
        } else {
            lines
        }
        .max(1);
        let query = picker.query().trim();
        let parsed = parse_line(query);
        let (items, note): (Items, String) = match parsed {
            Some((line, column)) => {
                let line = line.clamp(1, lines);
                let start = text.line_to_char(line - 1);
                let len = querion_core::position::line_content_len(text, line - 1).unwrap_or(0);
                let (label, at) = match column {
                    Some(column) => {
                        let column = column.max(1);
                        (
                            format!("go to line {line}, column {column}"),
                            start + (column - 1).min(len),
                        )
                    }
                    None => (format!("go to line {line}"), start),
                };
                let spot = Spot {
                    at: Where::Open(document),
                    selection: Selection::point(at),
                };
                let item = Item::new([Cell::matched(label)], Target::Spot(spot));
                (std::iter::once(item).collect(), format!("1–{lines}"))
            }
            None if query.is_empty() => {
                let primary = self.focused_view().selection.primary();
                let pos = cursor::cursor_position(text, primary);
                let now = text.char_to_line(pos.min(text.len_chars())) + 1;
                (
                    Items::default(),
                    format!("line {now} of {lines}, type a line number"),
                )
            }
            None => (Items::default(), "not a line number".to_owned()),
        };
        if let Some(picker) = &mut self.window.picker {
            picker.replace_items(items);
            picker.set_note(Some(note));
        }
    }

    /// The `?` list: each prefix, what it opens; `query` typed, the
    /// caret at `cursor`.
    pub(crate) fn prefix_picker(&mut self, query: &str, cursor: usize) {
        let items: Items = Prefix::ALL
            .into_iter()
            .map(|prefix| {
                Item::new(
                    [
                        Cell::styled(prefix.char().to_string(), CellStyle::Mark),
                        Cell::matched(prefix.label()),
                        Cell::styled(prefix.doc(), CellStyle::Dim),
                    ],
                    Target::Prefix(prefix),
                )
            })
            .collect();
        if self
            .open_picker(PickerKind::Prefixes, items, false)
            .is_some()
            && let Some(picker) = &mut self.window.picker
        {
            picker.set_query(query, cursor);
        }
    }

    /// Opens the picker `prefix` names with `rest` typed, the caret at
    /// `cursor`; the new picker remembers the prefix.
    pub(crate) fn open_prefix(&mut self, prefix: Prefix, rest: &str, cursor: usize) {
        let before = self.window.picker.as_ref().map(Picker::id);
        match prefix {
            Prefix::Commands => {
                self.command_palette(None, None);
                if let Some(picker) = &mut self.window.picker
                    && Some(picker.id()) != before
                {
                    picker.set_query(rest, cursor);
                }
            }
            Prefix::Line => self.line_picker(rest, cursor),
            Prefix::Help => self.prefix_picker(rest, cursor),
            Prefix::Outline => self.open_outline(None, rest, cursor),
        }
        if let Some(picker) = &mut self.window.picker
            && Some(picker.id()) != before
        {
            picker.set_prefix(Some(prefix));
        }
    }

    /// The file picker's query starting with a prefix on switches to its
    /// picker.
    pub(crate) fn switch_typed_prefix(&mut self) {
        let Some(picker) = &self.window.picker else {
            return;
        };
        if !matches!(picker.kind(), PickerKind::Files { .. }) || self.window.mode == Mode::Insert {
            return;
        }
        let query = picker.query().to_owned();
        let cursor = picker.cursor().saturating_sub(1);
        let Some((prefix, rest)) = split_prefix(&query) else {
            return;
        };
        let rest = rest.to_owned();
        self.open_prefix(prefix, &rest, cursor);
    }

    /// The prefix deleted: back to the file picker with the query kept.
    pub(crate) fn drop_prefix(&mut self) {
        let Some(picker) = &self.window.picker else {
            return;
        };
        let query = picker.query().to_owned();
        self.file_picker();
        if let Some(picker) = &mut self.window.picker {
            picker.set_query(&query, 0);
        }
    }
}

/// `<line>` or `<line>:<column>`, one-based.
fn parse_line(query: &str) -> Option<(usize, Option<usize>)> {
    let (line, column) = match query.split_once([':', ',']) {
        Some((line, column)) => (line.trim(), Some(column.trim())),
        None => (query, None),
    };
    let line = line.parse().ok()?;
    let column = match column {
        Some("") | None => None,
        Some(column) => Some(column.parse().ok()?),
    };
    Some((line, column))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_queries_are_a_line_and_maybe_a_column() {
        assert_eq!(parse_line("12"), Some((12, None)));
        assert_eq!(parse_line("12:4"), Some((12, Some(4))));
        assert_eq!(parse_line("12,4"), Some((12, Some(4))));
        assert_eq!(parse_line("12:"), Some((12, None)));
        assert_eq!(parse_line("x"), None);
        assert_eq!(parse_line("1:y"), None);
        assert_eq!(parse_line(""), None);
    }
}
