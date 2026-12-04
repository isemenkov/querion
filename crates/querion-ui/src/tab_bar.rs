use std::cell::RefCell;
use std::ops::Range;
use std::path::{Component as PathPart, Path};

use querion_core::RopeSlice;
use querion_core::grapheme::snap_to_grapheme_next;
use querion_editor::{DocumentId, Editor};
use querion_render::{Layer, Rect, Rgba, TextRun, TextSystem};

use crate::component::{Component, Frame, Size, TabBarMode, is_empty, push_clipped};
use crate::hit::{Hit, Side, contains};
use crate::icons::Icon;
use crate::lines::{Lines, Shaped};

const PADDING_Y: f32 = 2.0;
const SEPARATOR: f32 = 1.0;
const UNDERLINE: f32 = 2.0;
/// Cells a label takes at most; a longer one is cut at the left.
pub(crate) const LABEL_CELLS: usize = 32;
const SCRATCH: &str = "[scratch]";
const MORE: &str = "…";

/// One row over the panes with a tab per document of `Editor::tabs`:
/// the file name, with the parent directories that tell same-name files
/// apart, the modified icon (`[+]` with icons off) when modified. The
/// focused view's document is on the
/// text background with a bar under it, documents another view shows
/// are bright, the rest dim. Tabs wider than the row start at the first
/// one that keeps the focused view's fully in view, with `…` at an edge
/// where tabs are hidden.
#[derive(Debug, Default)]
pub struct TabBar {
    /// What each span of the last drawn row's x took the pointer to.
    spans: RefCell<Vec<(f32, f32, Hit)>>,
}

impl TabBar {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            spans: RefCell::new(Vec::new()),
        }
    }

    #[must_use]
    pub fn height(line_height: f32) -> f32 {
        line_height + 2.0 * PADDING_Y
    }

    /// Whether the bar is shown with `tabs` tabs.
    #[must_use]
    pub const fn shown(mode: TabBarMode, tabs: usize) -> bool {
        match mode {
            TabBarMode::Multiple => tabs >= 2,
            TabBarMode::Always => true,
            TabBarMode::Never => false,
        }
    }

    /// The tab labels in tab order, marks as icons with `icons`.
    #[must_use]
    pub fn labels(editor: &Editor, tabs: &[DocumentId], icons: bool) -> Vec<String> {
        let documents: Vec<_> = tabs
            .iter()
            .filter_map(|&id| editor.document(id).ok())
            .collect();
        let paths: Vec<Option<&Path>> = documents.iter().map(|doc| doc.path()).collect();
        names(&paths)
            .into_iter()
            .zip(&documents)
            .map(|(name, doc)| {
                let name = if doc.is_generated() { doc.name() } else { name };
                let name = cut_left(&name, LABEL_CELLS);
                if doc.is_modified() {
                    format!("{name} {}", Icon::Modified.show(icons))
                } else {
                    name
                }
            })
            .collect()
    }
}

/// Each path's file name with the fewest parent directories that tell
/// it apart from every other path's; `[scratch]` without a path.
pub(crate) fn names(paths: &[Option<&Path>]) -> Vec<String> {
    let parts: Vec<Option<Vec<String>>> = paths
        .iter()
        .map(|path| {
            path.map(|path| {
                path.components()
                    .filter_map(|part| match part {
                        PathPart::Normal(name) => Some(name.to_string_lossy().into_owned()),
                        PathPart::RootDir
                        | PathPart::Prefix(_)
                        | PathPart::CurDir
                        | PathPart::ParentDir => None,
                    })
                    .rev()
                    .collect()
            })
        })
        .collect();
    parts
        .iter()
        .enumerate()
        .map(|(n, own)| {
            let Some(own) = own else {
                return SCRATCH.to_owned();
            };
            let clash = |depth: usize| {
                parts.iter().enumerate().any(|(m, other)| {
                    m != n
                        && other.as_ref().is_some_and(|other| {
                            other.iter().take(depth).eq(own.iter().take(depth))
                        })
                })
            };
            let mut depth = 1;
            while depth < own.len() && clash(depth) {
                depth += 1;
            }
            let mut shown: Vec<&str> = own.iter().take(depth).map(String::as_str).collect();
            shown.reverse();
            shown.join("/")
        })
        .collect()
}

/// `text` in at most `cells` chars, cut at the left after `…` on a
/// grapheme boundary.
pub(crate) fn cut_left(text: &str, cells: usize) -> String {
    let len = text.chars().count();
    if len <= cells {
        return text.to_owned();
    }
    if cells == 0 {
        return String::new();
    }
    let cut = snap_to_grapheme_next(RopeSlice::from(text), len - (cells - 1));
    let rest: String = text.chars().skip(cut).collect();
    format!("{MORE}{rest}")
}

/// The tabs drawn in a row `room` wide, as an index range: all when they
/// fit, else from the first tab that keeps `current` fully in view with
/// `more` wide marks at an edge with tabs hidden past it. `widths` holds
/// each tab with its padding; `gap` lies between two tabs.
#[allow(clippy::cast_precision_loss)]
pub(crate) fn window(
    widths: &[f32],
    gap: f32,
    more: f32,
    room: f32,
    current: usize,
) -> Range<usize> {
    let span = |range: Range<usize>| -> f32 {
        widths[range.clone()].iter().sum::<f32>() + gap * range.len().saturating_sub(1) as f32
    };
    if widths.is_empty() || span(0..widths.len()) <= room {
        return 0..widths.len();
    }
    let current = current.min(widths.len() - 1);
    for start in 0..=current {
        let left = if start > 0 { more + gap } else { 0.0 };
        let mut end = start;
        while end < widths.len() {
            let right = if end + 1 < widths.len() {
                gap + more
            } else {
                0.0
            };
            if left + span(start..end + 1) + right > room {
                break;
            }
            end += 1;
        }
        if end > current {
            return start..end;
        }
    }
    current..current + 1
}

/// A tab's text color: bright for a document a view shows, else dim; a
/// panel's preview document always dim.
fn color(editor: &Editor, id: DocumentId, frame: &Frame<'_>) -> Rgba {
    if editor.preview_document() != Some(id)
        && editor.views().any(|(_, view)| view.document() == id)
    {
        frame.theme.status_foreground
    } else {
        frame.theme.status_inactive_foreground
    }
}

impl Component for TabBar {
    fn size(&self, editor: &Editor, frame: &Frame<'_>) -> Size {
        if Self::shown(frame.options.tab_bar, editor.tabs().len()) {
            Size::Top(Self::height(frame.line_height))
        } else {
            Size::Top(0.0)
        }
    }

    fn lines(&self, editor: &Editor, area: Rect, frame: &Frame<'_>, lines: &mut Lines) {
        if is_empty(area) {
            return;
        }
        let tabs = editor.tabs();
        for (n, label) in Self::labels(editor, &tabs, frame.options.icons)
            .iter()
            .enumerate()
        {
            lines.push(n, label);
        }
        lines.push(tabs.len(), MORE);
    }

    #[allow(clippy::cast_precision_loss)]
    fn render(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
        layer: &mut Layer,
    ) {
        let mut spans = self.spans.borrow_mut();
        spans.clear();
        if is_empty(area) {
            return;
        }
        push_clipped(&mut layer.under, area, frame.theme.status_background, area);
        let tabs = editor.tabs();
        if shaped.len() != tabs.len() + 1 {
            return;
        }
        let pad = frame.cell_width;
        let widths: Vec<f32> = (0..tabs.len())
            .map(|n| shaped.get(n).map_or(0.0, |line| line.width()) + 2.0 * pad)
            .collect();
        let more = shaped.get(tabs.len()).map_or(0.0, |line| line.width()) + 2.0 * pad;
        let focused = editor.focused_view().document();
        let current = tabs.iter().position(|&id| id == focused).unwrap_or(0);
        let shown = window(&widths, SEPARATOR, more, area.width, current);
        let first = shaped.lines().start;
        let y = area.y + PADDING_Y;
        let dim = frame.theme.status_inactive_foreground;
        let mut x = area.x;
        let mark = |x: f32, layer: &mut Layer| {
            layer.text.push(TextRun {
                lines: first + tabs.len()..first + tabs.len() + 1,
                origin: (x + pad, y),
                clip: area,
                color: dim,
            });
        };
        if shown.start > 0 {
            mark(x, layer);
            let document = tabs[shown.start - 1];
            spans.push((
                x,
                x + more + SEPARATOR,
                Hit::TabEdge {
                    side: Side::Left,
                    document,
                },
            ));
            x += more + SEPARATOR;
        }
        for n in shown.clone() {
            let rect = Rect::new(x, area.y, widths[n], area.height);
            spans.push((x, x + widths[n] + SEPARATOR, Hit::Tab { document: tabs[n] }));
            if tabs[n] == focused {
                push_clipped(&mut layer.under, rect, frame.theme.background, area);
                let bar = Rect::new(x, area.y + area.height - UNDERLINE, widths[n], UNDERLINE);
                push_clipped(&mut layer.under, bar, frame.theme.line_number_current, area);
            }
            layer.text.push(TextRun {
                lines: first + n..first + n + 1,
                origin: (x + pad, y),
                clip: rect,
                color: color(editor, tabs[n], frame),
            });
            x += widths[n];
            if n + 1 < tabs.len() {
                let line = Rect::new(x, area.y, SEPARATOR, area.height);
                push_clipped(&mut layer.under, line, frame.theme.separator, area);
                x += SEPARATOR;
            }
        }
        if shown.end < tabs.len() {
            mark(x, layer);
            spans.push((
                x,
                x + more,
                Hit::TabEdge {
                    side: Side::Right,
                    document: tabs[shown.end],
                },
            ));
        }
    }

    fn hit(
        &self,
        _editor: &Editor,
        area: Rect,
        _frame: &Frame<'_>,
        _text: &TextSystem,
        point: (f32, f32),
    ) -> Option<Hit> {
        if !contains(area, point) {
            return None;
        }
        let spans = self.spans.borrow();
        let hit = spans
            .iter()
            .find(|(left, right, _)| *left <= point.0 && point.0 < *right)
            .map_or(Hit::None, |&(_, _, hit)| hit);
        Some(hit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(paths: &[Option<&str>]) -> Vec<String> {
        let paths: Vec<Option<&Path>> = paths.iter().map(|path| path.map(Path::new)).collect();
        names(&paths)
    }

    #[test]
    fn same_names_get_parents_until_they_differ() {
        assert_eq!(
            named(&[
                Some("/w/crates/core/src/mod.rs"),
                Some("/w/crates/ui/src/mod.rs"),
                Some("/w/main.rs"),
                None,
                Some("/w/mod.rs"),
                None,
            ]),
            [
                "core/src/mod.rs",
                "ui/src/mod.rs",
                "main.rs",
                "[scratch]",
                "w/mod.rs",
                "[scratch]"
            ]
        );
        assert_eq!(
            named(&[Some("/a/x/y/lib.rs"), Some("/b/x/y/lib.rs"), Some("lib.rs")]),
            ["a/x/y/lib.rs", "b/x/y/lib.rs", "lib.rs"]
        );
        assert_eq!(named(&[Some("/same"), Some("/same")]), ["same", "same"]);
        assert_eq!(named(&[]), Vec::<String>::new());
    }

    #[test]
    fn long_labels_are_cut_at_the_left_on_a_grapheme() {
        assert_eq!(cut_left("abc", 3), "abc");
        assert_eq!(cut_left("abcdef", 4), "…def");
        assert_eq!(cut_left("abcdef", 1), "…");
        assert_eq!(cut_left("abcdef", 0), "");
        assert_eq!(cut_left("xe\u{301}fg", 3), "…fg");
        assert_eq!(cut_left("abe\u{301}g", 3), "…g");
        let long = format!("{}/file.rs", "d".repeat(40));
        let cut = cut_left(&long, LABEL_CELLS);
        assert_eq!(cut.chars().count(), LABEL_CELLS);
        assert!(cut.starts_with('…') && cut.ends_with("/file.rs"));
    }

    #[test]
    fn the_window_keeps_the_current_tab_in_view() {
        let widths = [10.0; 6];
        assert_eq!(window(&widths, 1.0, 3.0, 100.0, 5), 0..6);
        assert_eq!(window(&widths, 1.0, 3.0, 65.0, 0), 0..6);
        assert_eq!(window(&widths, 1.0, 3.0, 40.0, 0), 0..3);
        assert_eq!(window(&widths, 1.0, 3.0, 40.0, 2), 0..3);
        assert_eq!(window(&widths, 1.0, 3.0, 40.0, 3), 1..3 + 1);
        assert_eq!(window(&widths, 1.0, 3.0, 40.0, 5), 3..6);
        assert_eq!(window(&widths, 1.0, 3.0, 5.0, 4), 4..5);
        assert_eq!(window(&[], 1.0, 3.0, 40.0, 0), 0..0);
        assert_eq!(window(&[10.0, 50.0, 10.0], 1.0, 3.0, 40.0, 1), 1..2);
    }

    #[test]
    fn the_mode_says_when_the_bar_is_shown() {
        assert!(!TabBar::shown(TabBarMode::Multiple, 1));
        assert!(TabBar::shown(TabBarMode::Multiple, 2));
        assert!(TabBar::shown(TabBarMode::Always, 1));
        assert!(!TabBar::shown(TabBarMode::Never, 3));
    }
}
