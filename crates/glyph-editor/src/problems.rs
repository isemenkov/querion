//! The Problems panel's groups: the diagnostics of the open documents.

use std::path::Path;
use std::sync::Arc;

use glyph_core::grapheme::next_grapheme_boundary;
use glyph_core::{RopeSlice, Selection};

use crate::cursor;
use crate::diagnostic::Severity;
use crate::document::{Document, DocumentId};
use crate::editor::Editor;
use crate::jump::{Spot, Where};
use crate::panel::{Entry, Group, severity_counts};

impl Editor {
    /// One group per open document with diagnostics, in tab order; in a
    /// group by severity, then position. A document's group is built
    /// again only when its diagnostics or its path changed.
    pub(crate) fn problem_groups(&mut self) -> Vec<Arc<Group>> {
        let tabs = self.tabs();
        let mut cache = std::mem::take(&mut self.problem_cache);
        let mut groups = Vec::new();
        for id in tabs {
            let Some(doc) = self.documents.get(&id) else {
                continue;
            };
            if doc.diagnostics.is_empty() {
                continue;
            }
            let path = doc.path().map(Path::to_path_buf);
            let group = match cache.remove(&id) {
                Some((stamp, built, group)) if stamp == doc.diagnostics_stamp && built == path => {
                    group
                }
                _ => Arc::new(self.problem_group(id, doc)),
            };
            groups.push(Arc::clone(&group));
            self.problem_cache
                .insert(id, (doc.diagnostics_stamp, path, group));
        }
        groups
    }

    fn problem_group(&self, id: DocumentId, doc: &Document) -> Group {
        let mut order: Vec<usize> = (0..doc.diagnostics.len()).collect();
        order.sort_by_key(|&n| {
            let item = &doc.diagnostics[n];
            (item.severity, item.start, item.end)
        });
        let text = doc.rope.slice(..);
        let entries: Vec<Entry> = order
            .into_iter()
            .map(|n| {
                let item = &doc.diagnostics[n];
                let end = if item.end > item.start {
                    item.end
                } else {
                    next_grapheme_boundary(text, item.start)
                };
                let line = cursor::line_of(text, item.start);
                let column = column_in_line(text, line, item.start);
                let origin: Vec<&str> = [item.source.as_deref(), item.code.as_deref()]
                    .into_iter()
                    .flatten()
                    .collect();
                Entry {
                    key: format!("{}:{}:{}", item.start, item.end, item.message),
                    label: item.message.lines().next().unwrap_or_default().to_owned(),
                    detail: origin.join(" "),
                    right: format!("{}:{}", line + 1, column + 1),
                    severity: Some(item.severity),
                    spot: Spot {
                        at: Where::Open(id),
                        selection: Selection::single(item.start, end.max(item.start)),
                    },
                }
            })
            .collect();
        let count = |severity| {
            entries
                .iter()
                .filter(|entry| entry.severity == Some(severity))
                .count()
        };
        let right = severity_counts(count(Severity::Error), count(Severity::Warning));
        let (label, detail) = self.file_label(doc);
        Group {
            key: group_key(id, doc.path()),
            label,
            detail,
            right,
            entries,
        }
    }

    /// A group's file name and its parent directory relative to the
    /// working directory.
    pub(crate) fn file_label(&self, doc: &Document) -> (String, String) {
        match doc.path() {
            Some(path) => path_label(self, path),
            None => (doc.name(), String::new()),
        }
    }
}

pub(crate) fn path_label(editor: &Editor, path: &Path) -> (String, String) {
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let parent = path
        .parent()
        .map(|parent| editor.relative(parent))
        .unwrap_or_default();
    (name, parent)
}

/// The grapheme column of `pos` on `line`; counted in chars when the
/// line up to it is ASCII, where every char is one grapheme.
pub(crate) fn column_in_line(text: RopeSlice<'_>, line: usize, pos: usize) -> usize {
    let start = text.line_to_char(line);
    let pos = pos.clamp(start, text.len_chars());
    if text.char_to_byte(pos) - text.char_to_byte(start) == pos - start {
        return pos - start;
    }
    cursor::grapheme_column(text, pos)
}

pub(crate) fn group_key(id: DocumentId, path: Option<&Path>) -> String {
    path.map_or_else(|| format!("#{id}"), |path| path.display().to_string())
}
