use glyph_core::grapheme::next_grapheme_boundary;
use glyph_core::{Assoc, ChangeSet, Selection};

use crate::command::{Command, Context, Scope};
use crate::cursor;
use crate::error::EditorError;
use crate::jump::jumping;

pub(crate) const BUILTIN: [Command; 2] = [
    Command {
        name: "goto_next_diagnostic",
        doc: "Select the next diagnostic, wrapping at the end.",
        run: goto_next_diagnostic,
        scope: Scope::Text,
    },
    Command {
        name: "goto_prev_diagnostic",
        doc: "Select the previous diagnostic, wrapping at the start.",
        run: goto_prev_diagnostic,
        scope: Scope::Text,
    },
];

/// Most severe first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

impl Severity {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
            Self::Hint => "hint",
        }
    }
}

/// A language server's finding over the chars `start..end`, which may be
/// empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub start: usize,
    pub end: usize,
    pub severity: Severity,
    pub message: String,
    /// What reported it, such as `rustc`.
    pub source: Option<String>,
    pub code: Option<String>,
}

impl Diagnostic {
    /// Whether the char at `pos` is in it; an empty one covers only its
    /// position.
    #[must_use]
    pub const fn covers(&self, pos: usize) -> bool {
        if self.start == self.end {
            pos == self.start
        } else {
            self.start <= pos && pos < self.end
        }
    }

    /// The message's first line, with its severity, code and source:
    /// `error: mismatched types (rustc E0308)`.
    #[must_use]
    pub fn summary(&self) -> String {
        let first = self.message.lines().next().unwrap_or_default();
        let origin: Vec<&str> = [self.source.as_deref(), self.code.as_deref()]
            .into_iter()
            .flatten()
            .collect();
        let origin = (!origin.is_empty()).then(|| format!("({})", origin.join(" ")));
        let parts: Vec<&str> = [Some(first), origin.as_deref()]
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect();
        format!("{}: {}", self.severity.name(), parts.join(" "))
    }
}

/// Sorted by start, then end; every range cut to `len` chars.
pub(crate) fn settle(items: &mut [Diagnostic], len: usize) {
    for item in items.iter_mut() {
        item.start = item.start.min(len);
        item.end = item.end.clamp(item.start, len);
    }
    items.sort_by_key(|item| (item.start, item.end));
}

/// Moves each diagnostic with the text `changes` makes: text inserted at
/// a range's ends stays outside it, a range whose text is deleted shrinks.
pub(crate) fn map_diagnostics(items: &mut [Diagnostic], changes: &ChangeSet) {
    if items.is_empty() || changes.is_identity() {
        return;
    }
    let mut positions: Vec<(usize, Assoc)> = items
        .iter()
        .flat_map(|item| [(item.start, Assoc::After), (item.end, Assoc::Before)])
        .collect();
    changes.map_positions(&mut positions);
    let (pairs, _) = positions.as_chunks::<2>();
    for (item, [(start, _), (end, _)]) in items.iter_mut().zip(pairs) {
        item.start = *start;
        item.end = (*end).max(item.start);
    }
    items.sort_by_key(|item| (item.start, item.end));
}

/// The index of the diagnostic `count` steps after `pos` or before it,
/// by start, wrapping; `None` without diagnostics.
fn step(items: &[Diagnostic], pos: usize, count: usize, forward: bool) -> Option<usize> {
    if items.is_empty() {
        return None;
    }
    let len = items.len();
    let first = if forward {
        items.partition_point(|item| item.start <= pos) % len
    } else {
        items
            .partition_point(|item| item.start < pos)
            .checked_sub(1)
            .unwrap_or(len - 1)
    };
    let more = (count - 1) % len;
    Some(if forward {
        (first + more) % len
    } else {
        (first + len - more) % len
    })
}

fn goto(ctx: &mut Context<'_>, forward: bool) -> Result<(), EditorError> {
    let text = ctx.text().slice(..);
    let primary = ctx.selection().primary();
    let pos = if forward {
        cursor::cursor_position(text, primary)
    } else {
        primary.from()
    };
    let items = ctx.document().diagnostics();
    let Some(idx) = step(items, pos, ctx.count(), forward) else {
        ctx.editor_mut().set_message("no diagnostics");
        return Ok(());
    };
    let item = &items[idx];
    let end = if item.end > item.start {
        item.end
    } else {
        next_grapheme_boundary(text, item.start)
    };
    ctx.set_selection(Selection::single(item.start, end.max(item.start)))
}

fn goto_next_diagnostic(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    jumping(ctx, |ctx| goto(ctx, true))
}

fn goto_prev_diagnostic(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    jumping(ctx, |ctx| goto(ctx, false))
}

#[cfg(test)]
mod tests {
    use glyph_core::Edit;

    use super::*;

    fn item(start: usize, end: usize) -> Diagnostic {
        Diagnostic {
            start,
            end,
            severity: Severity::Error,
            message: "m".to_owned(),
            source: None,
            code: None,
        }
    }

    fn ranges(items: &[Diagnostic]) -> Vec<(usize, usize)> {
        items.iter().map(|item| (item.start, item.end)).collect()
    }

    fn mapped(len: usize, list: &[(usize, usize)], edits: Vec<Edit>) -> Vec<(usize, usize)> {
        let mut items: Vec<Diagnostic> = list.iter().map(|&(a, b)| item(a, b)).collect();
        let changes = ChangeSet::from_edits(len, edits).unwrap_or_else(|err| panic!("{err}"));
        map_diagnostics(&mut items, &changes);
        ranges(&items)
    }

    #[test]
    fn inserts_before_inside_and_after_move_or_grow() {
        let list = [(4, 8)];
        assert_eq!(mapped(10, &list, vec![Edit::insert(1, "xx")]), [(6, 10)]);
        assert_eq!(mapped(10, &list, vec![Edit::insert(6, "xx")]), [(4, 10)]);
        assert_eq!(mapped(10, &list, vec![Edit::insert(9, "xx")]), [(4, 8)]);
        assert_eq!(mapped(10, &list, vec![Edit::insert(4, "xx")]), [(6, 10)]);
        assert_eq!(mapped(10, &list, vec![Edit::insert(8, "xx")]), [(4, 8)]);
    }

    #[test]
    fn deletes_before_inside_over_and_after_move_or_shrink() {
        let list = [(4, 8)];
        assert_eq!(mapped(10, &list, vec![Edit::delete(0, 2)]), [(2, 6)]);
        assert_eq!(mapped(10, &list, vec![Edit::delete(5, 7)]), [(4, 6)]);
        assert_eq!(mapped(10, &list, vec![Edit::delete(2, 6)]), [(2, 4)]);
        assert_eq!(mapped(10, &list, vec![Edit::delete(3, 9)]), [(3, 3)]);
        assert_eq!(mapped(10, &list, vec![Edit::delete(8, 10)]), [(4, 8)]);
    }

    #[test]
    fn empty_ranges_stay_empty_and_order_is_kept() {
        assert_eq!(mapped(10, &[(5, 5)], vec![Edit::insert(5, "ab")]), [(7, 7)]);
        assert_eq!(
            mapped(10, &[(1, 2), (6, 9)], vec![Edit::delete(0, 7)]),
            [(0, 0), (0, 2)]
        );
        assert_eq!(mapped(10, &[], vec![Edit::delete(0, 7)]), []);
    }

    #[test]
    fn settle_sorts_and_cuts_to_the_text() {
        let mut items = vec![item(9, 20), item(2, 1), item(30, 40)];
        settle(&mut items, 10);
        assert_eq!(ranges(&items), [(2, 2), (9, 10), (10, 10)]);
    }

    #[test]
    fn steps_wrap_both_ways() {
        let items = [item(2, 3), item(5, 6), item(9, 9)];
        assert_eq!(step(&items, 0, 1, true), Some(0));
        assert_eq!(step(&items, 2, 1, true), Some(1));
        assert_eq!(step(&items, 9, 1, true), Some(0));
        assert_eq!(step(&items, 3, 2, true), Some(2));
        assert_eq!(step(&items, 3, 4, true), Some(1));
        assert_eq!(step(&items, 6, 1, false), Some(1));
        assert_eq!(step(&items, 5, 1, false), Some(0));
        assert_eq!(step(&items, 2, 1, false), Some(2));
        assert_eq!(step(&items, 0, 1, false), Some(2));
        assert_eq!(step(&items, 10, 2, false), Some(1));
        assert_eq!(step(&items, 10, 4, false), Some(2));
        assert_eq!(step(&[], 0, 1, true), None);
    }

    #[test]
    fn covers_and_summary() {
        assert!(item(2, 4).covers(2) && item(2, 4).covers(3) && !item(2, 4).covers(4));
        assert!(item(3, 3).covers(3) && !item(3, 3).covers(4));
        let diagnostic = Diagnostic {
            message: "mismatched types\nexpected u32".to_owned(),
            source: Some("rustc".to_owned()),
            code: Some("E0308".to_owned()),
            ..item(0, 1)
        };
        assert_eq!(
            diagnostic.summary(),
            "error: mismatched types (rustc E0308)"
        );
        let bare = Diagnostic {
            severity: Severity::Hint,
            message: String::new(),
            code: Some("x".to_owned()),
            ..item(0, 1)
        };
        assert_eq!(bare.summary(), "hint: (x)");
        assert_eq!(
            [Severity::Warning, Severity::Info].map(Severity::name),
            ["warning", "info"]
        );
        assert!(Severity::Error < Severity::Hint);
    }
}
