use std::cell::RefCell;
use std::ops::Range;

use querion_core::RopeSlice;
use querion_core::grapheme::snap_to_grapheme_prev;
use querion_editor::completion::matched_all;
use querion_editor::{Editor, MarkupRow, Menu, Role};
use querion_render::{ColorSpan, Face, Layer, Rect, Rgba, TextRun, TextSystem};

use crate::code_block::CORNER;
use crate::component::{Component, Frame, Over, Places, Size, clipped, is_empty};
use crate::hit::{Hit, contains};
use crate::icons::Icon;
use crate::lines::{Lines, Shaped};
use crate::rounded::{Corners, RoundedBox, inset};
use crate::theme::Theme;

const PADDING: f32 = 4.0;
const BORDER: f32 = 1.0;
const MAX_CELLS: usize = 80;
const HEIGHT_SHARE: f32 = 0.6;
const DOC_CELLS: usize = 60;

/// The hover popup, the completion menu with the selected item's
/// documentation beside it, and the signature help box of the focused
/// view, each a rounded box on `popup-background` with a `border` line,
/// the menu and its documentation joined as one,
/// anchored where the panes drew the anchor char in this frame: below
/// its line, above when there is no room, pushed left to stay in the
/// window. Nothing is drawn for an anchor out of view.
#[derive(Debug, Default)]
pub struct Popup {
    parts: RefCell<Parts>,
    boxes: RefCell<Vec<Rect>>,
}

/// The component's lines of each box, and the cells each is wide.
#[derive(Debug, Default, Clone)]
struct Parts {
    hover: Part,
    menu: Part,
    doc: Part,
    signature: Part,
}

#[derive(Debug, Default, Clone)]
struct Part {
    lines: Range<usize>,
    cells: usize,
}

impl Popup {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The columns and rows a popup may take in `area`.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn room(area: Rect, frame: &Frame<'_>) -> (usize, usize) {
        let inset = 2.0 * (PADDING + BORDER);
        let columns = if frame.cell_width > 0.0 {
            ((area.width - inset) / frame.cell_width).floor().max(0.0) as usize
        } else {
            0
        };
        let rows = if frame.line_height > 0.0 {
            ((frame.size.1 * HEIGHT_SHARE - inset) / frame.line_height)
                .floor()
                .max(0.0) as usize
        } else {
            0
        };
        (columns.min(MAX_CELLS), rows)
    }
}

/// The box for `cells` by `rows` of text.
#[allow(clippy::cast_precision_loss)]
fn box_size(cells: usize, rows: usize, frame: &Frame<'_>) -> (f32, f32) {
    let inset = 2.0 * (PADDING + BORDER);
    (
        cells as f32 * frame.cell_width + inset,
        rows as f32 * frame.line_height + inset,
    )
}

/// A box of `size` at `anchor`'s line: below it, or above when `above`,
/// on the other side when only that has room, the text starting at the
/// anchor's left edge, pushed left to stay in `area`.
fn place(anchor: Rect, (width, height): (f32, f32), area: Rect, above: bool) -> Rect {
    let below_y = anchor.y + anchor.height;
    let above_y = anchor.y - height;
    let bottom = area.y + area.height;
    let fits_below = below_y + height <= bottom;
    let fits_above = above_y >= area.y;
    let y = match (above, fits_above, fits_below) {
        (true, true, _) | (false, true, false) => above_y,
        (false, _, true) | (true, false, true) => below_y,
        (_, false, false) => {
            if anchor.y - area.y > bottom - below_y {
                above_y
            } else {
                below_y
            }
        }
    };
    let right = area.x + area.width;
    let mut x = anchor.x - PADDING - BORDER;
    if x + width > right {
        x = right - width;
    }
    Rect::new(x.max(area.x), y, width, height)
}

/// The documentation box of `size` touching `menu`: right of it, else
/// left, else none; tops aligned, bottoms when the menu is `above`.
fn beside(menu: Rect, (width, height): (f32, f32), area: Rect, above: bool) -> Option<Rect> {
    let x = if menu.x + menu.width + width <= area.x + area.width {
        menu.x + menu.width
    } else if menu.x - width >= area.x {
        menu.x - width
    } else {
        return None;
    };
    let y = if above {
        menu.y + menu.height - height
    } else {
        menu.y
    };
    Some(Rect::new(x, y, width, height))
}

/// The rounded corners of the completion menu and of its documentation
/// box touching it on the left or right: the outer ones, and of the
/// touching ones those the other box does not cover.
fn join_corners(menu: Rect, doc: Rect) -> (Corners, Corners) {
    const SLACK: f32 = 0.5;
    let exposed = |edge: f32, past: f32| edge > past + SLACK;
    let (menu_bottom, doc_bottom) = (menu.y + menu.height, doc.y + doc.height);
    let menu_top = exposed(doc.y, menu.y);
    let menu_low = exposed(menu_bottom, doc_bottom);
    let doc_top = exposed(menu.y, doc.y);
    let doc_low = exposed(doc_bottom, menu_bottom);
    if doc.x + SLACK >= menu.x + menu.width {
        (
            Corners {
                top_right: menu_top,
                bottom_right: menu_low,
                ..Corners::ALL
            },
            Corners {
                top_left: doc_top,
                bottom_left: doc_low,
                ..Corners::ALL
            },
        )
    } else {
        (
            Corners {
                top_left: menu_top,
                bottom_left: menu_low,
                ..Corners::ALL
            },
            Corners {
                top_right: doc_top,
                bottom_right: doc_low,
                ..Corners::ALL
            },
        )
    }
}

fn cells(text: &str) -> usize {
    text.chars().count()
}

/// `text` in at most `room` chars, cut at the right with `…`.
fn cut(text: &str, room: usize) -> String {
    if cells(text) <= room {
        return text.to_owned();
    }
    if room == 0 {
        return String::new();
    }
    let kept = snap_to_grapheme_prev(RopeSlice::from(text), room - 1);
    let mut out: String = text.chars().take(kept).collect();
    out.push('…');
    out
}

pub(crate) fn role_color(theme: &Theme, role: Role) -> Option<Rgba> {
    match role {
        Role::Text => None,
        Role::Heading => Some(theme.markup_heading),
        Role::Code => Some(theme.markup_code),
        Role::Link => Some(theme.markup_link),
        Role::Emphasis => Some(theme.mark),
        Role::Dim => Some(theme.status_inactive_foreground),
        Role::Severity(severity) => Some(theme.severity(severity)),
        Role::Active => Some(theme.signature_active),
        Role::Syntax(name) => theme.syntax_style(name).and_then(|style| style.color),
        Role::Diff { mark, staged } => Some(theme.diff_mark(mark, staged)),
    }
}

/// `bytes` drawn in `role`'s color and face, in `text` when the role
/// is a highlight name whose style has no color.
pub(crate) fn role_span(
    theme: &Theme,
    role: Role,
    bytes: std::ops::Range<usize>,
    text: Rgba,
) -> Option<ColorSpan> {
    if let Role::Syntax(name) = role {
        return theme.syntax_span(name, bytes, text);
    }
    role_color(theme, role).map(|color| ColorSpan {
        bytes,
        color,
        face: Face::Regular,
    })
}

fn push_rows(rows: &[MarkupRow], theme: &Theme, lines: &mut Lines) -> Part {
    let start = lines.len();
    let mut widest = 0;
    for (n, row) in rows.iter().enumerate() {
        widest = widest.max(cells(&row.text));
        let colors = row
            .spans
            .iter()
            .filter_map(|span| role_span(theme, span.role, span.bytes.clone(), theme.foreground));
        lines.push_colored(n, RopeSlice::from(row.text.as_str()), colors);
    }
    Part {
        lines: start..lines.len(),
        cells: widest,
    }
}

/// `text` in `room` cells: its `params` cut first, then its end, each
/// cut marked with `…`; with the pieces of `text` kept, each with the
/// byte it starts at in the result.
fn fit(
    text: &str,
    params: Option<Range<usize>>,
    room: usize,
) -> (String, Vec<(Range<usize>, usize)>) {
    let mut pieces = std::iter::once(0..text.len()).collect::<Vec<_>>();
    let over = cells(text).saturating_sub(room);
    if over > 0
        && let Some(params) = params.filter(|params| !params.is_empty())
    {
        let inner = &text[params.clone()];
        let keep = snap_to_grapheme_prev(
            RopeSlice::from(inner),
            cells(inner).saturating_sub(over + 1),
        );
        let kept = inner
            .char_indices()
            .nth(keep)
            .map_or(inner.len(), |(at, _)| at);
        pieces = vec![0..params.start + kept, params.end..text.len()];
    }
    let mut out = String::new();
    let mut placed = Vec::new();
    for (n, piece) in pieces.into_iter().enumerate() {
        if n > 0 {
            out.push('…');
        }
        placed.push((piece.clone(), out.len()));
        out.push_str(&text[piece]);
    }
    if cells(&out) > room {
        out = cut(&out, room);
        let limit = out.strip_suffix('…').map_or(out.len(), str::len);
        placed.retain(|(_, at)| *at < limit);
        for (piece, at) in &mut placed {
            piece.end = piece.end.min(piece.start + (limit - *at));
        }
    }
    (out, placed)
}

/// The parts of `bytes` of the text that `fit` kept, in the result.
fn placed_in(placed: &[(Range<usize>, usize)], bytes: &Range<usize>) -> Vec<Range<usize>> {
    placed
        .iter()
        .filter_map(|(piece, at)| {
            let start = bytes.start.max(piece.start);
            let end = bytes.end.min(piece.end);
            (start < end).then(|| start - piece.start + at..end - piece.start + at)
        })
        .collect()
}

/// A menu row: the kind, an icon in one cell with `icons` else a
/// two-letter tag, the item's shown text colored by its syntax or kind
/// with the label's matched chars, the detail left at the right, in
/// `width` cells.
fn menu_row(
    menu: &Menu,
    n: usize,
    indices: &[u32],
    width: usize,
    theme: &Theme,
    icons: bool,
) -> (String, Vec<ColorSpan>) {
    let (Some(item), Some(shown)) = (menu.item(n), menu.shown(n)) else {
        return (String::new(), Vec::new());
    };
    let (kind, kind_cells) = match (item.kind, icons) {
        (Some(kind), true) => (Icon::for_kind(kind).show(true), 1),
        (None, true) => (" ", 1),
        (_, false) => (item.kind_tag(), 2),
    };
    let mut row = format!("{kind:<kind_cells$} ");
    let dim = theme.status_inactive_foreground;
    let mut spans = Vec::new();
    if !kind.trim().is_empty() {
        spans.push(ColorSpan {
            bytes: 0..kind.len(),
            color: dim,
            face: Face::Regular,
        });
    }
    let room = width.saturating_sub(kind_cells + 1);
    let (text, placed) = fit(&shown.text, shown.params.clone(), room);
    let text_start = row.len();
    row.push_str(&text);
    let at = |bytes: &Range<usize>| {
        placed_in(&placed, bytes)
            .into_iter()
            .map(|placed| text_start + placed.start..text_start + placed.end)
    };
    if item.deprecated {
        spans.push(ColorSpan {
            bytes: text_start..row.len(),
            color: dim,
            face: Face::Regular,
        });
    } else {
        for (bytes, name) in shown.colors() {
            spans.extend(
                at(&bytes).filter_map(|bytes| {
                    role_span(theme, Role::Syntax(name), bytes, theme.foreground)
                }),
            );
        }
    }
    let label = &shown.text[shown.label.clone()];
    for (n, (from, c)) in label.char_indices().enumerate() {
        if u32::try_from(n).is_ok_and(|n| indices.binary_search(&n).is_ok()) {
            let from = shown.label.start + from;
            spans.extend(at(&(from..from + c.len_utf8())).map(|bytes| ColorSpan {
                bytes,
                color: theme.picker_match,
                face: Face::Regular,
            }));
        }
    }
    let left = room.saturating_sub(cells(&text));
    if let Some(detail) = &shown.detail
        && left > 1
    {
        let detail = cut(detail, left - 1);
        let pad = left - cells(&detail);
        row.extend(std::iter::repeat_n(' ', pad));
        let start = row.len();
        row.push_str(&detail);
        spans.push(ColorSpan {
            bytes: start..row.len(),
            color: dim,
            face: Face::Regular,
        });
    }
    spans.sort_by_key(|span| span.bytes.start);
    let mut kept: Vec<ColorSpan> = Vec::new();
    for span in spans {
        match kept.last_mut() {
            Some(last) if span.bytes.start < last.bytes.end => {
                if span.color == theme.picker_match {
                    let end = last.bytes.end;
                    last.bytes.end = span.bytes.start;
                    let tail = span.bytes.end..end;
                    let (color, face) = (last.color, last.face);
                    kept.push(span);
                    if !tail.is_empty() {
                        kept.push(ColorSpan {
                            bytes: tail,
                            color,
                            face,
                        });
                    }
                }
            }
            _ => kept.push(span),
        }
    }
    kept.retain(|span| !span.bytes.is_empty());
    (row, kept)
}

impl Component for Popup {
    fn size(&self, _editor: &Editor, _frame: &Frame<'_>) -> Size {
        Size::Overlay(Over::Workspace)
    }

    fn popup_size(&self, area: Rect, frame: &Frame<'_>) -> Option<(usize, usize)> {
        Some(Self::room(area, frame))
    }

    fn lines(&self, editor: &Editor, _area: Rect, frame: &Frame<'_>, lines: &mut Lines) {
        let mut parts = Parts::default();
        let popups = editor.popups();
        let (columns, rows) = popups.size();
        let focused = editor.focused();
        let theme = frame.theme;
        if let Some(hover) = popups.hover().filter(|h| h.view() == focused) {
            let all = hover.markup().rows(columns);
            let end = hover.scroll().saturating_add(rows).min(all.len());
            parts.hover = push_rows(&all[hover.scroll().min(end)..end], theme, lines);
        }
        if let Some(menu) = popups.menu().filter(|m| m.view() == focused) {
            let width = menu.width().min(columns).max(4);
            let shown = menu.scroll()
                ..menu
                    .scroll()
                    .saturating_add(popups.menu_rows())
                    .min(menu.len());
            let labels: Vec<&str> = shown
                .clone()
                .filter_map(|n| menu.item(n).map(|item| item.label.as_str()))
                .collect();
            let indices = matched_all(labels, menu.query());
            let start = lines.len();
            for (n, indices) in shown.zip(&indices) {
                let (row, spans) = menu_row(menu, n, indices, width, theme, frame.options.icons);
                lines.push_colored(n, RopeSlice::from(row.as_str()), spans);
            }
            parts.menu = Part {
                lines: start..lines.len(),
                cells: width,
            };
            if let Some(doc) = menu.doc() {
                let all = doc.rows(DOC_CELLS.min(columns));
                parts.doc = push_rows(&all[..rows.min(all.len())], theme, lines);
            }
        }
        if let Some(signature) = popups.signature().filter(|s| s.view() == focused) {
            let all = signature.markup().rows(columns);
            parts.signature = push_rows(&all[..rows.min(all.len())], theme, lines);
        }
        *self.parts.borrow_mut() = parts;
    }

    fn render(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
        layer: &mut Layer,
    ) {
        let mut boxes = self.boxes.borrow_mut();
        boxes.clear();
        if is_empty(area) {
            return;
        }
        let parts = self.parts.borrow();
        let ours = shaped.lines();
        let Places {
            hover,
            menu,
            cursor,
        } = frame.places;
        let mut draw = |part: &Part,
                        at: Rect,
                        corners: Corners,
                        selected: Option<usize>,
                        layer: &mut Layer| {
            if let Some(shown) = clipped(at, area) {
                RoundedBox::new(at, CORNER, corners).push(
                    &mut layer.under,
                    shown,
                    frame.theme.border,
                );
            }
            let inner = inset(at, BORDER);
            let inner_box = RoundedBox::new(inner, CORNER - BORDER, corners);
            if let Some(shown) = clipped(inner, area) {
                inner_box.push(&mut layer.under, shown, frame.theme.popup_background);
            }
            let text = Rect::new(
                inner.x + PADDING,
                inner.y + PADDING,
                inner.width - 2.0 * PADDING,
                inner.height - 2.0 * PADDING,
            );
            if let Some(n) = selected {
                #[allow(clippy::cast_precision_loss)]
                let row = Rect::new(
                    inner.x,
                    text.y + n as f32 * frame.line_height,
                    inner.width,
                    frame.line_height,
                );
                if let Some(row) = clipped(row, area) {
                    inner_box.push(&mut layer.under, row, frame.theme.selection);
                }
            }
            let clip = clipped(text, area).unwrap_or_default();
            debug_assert!(part.lines.start >= ours.start && part.lines.end <= ours.end);
            layer.text.push(TextRun {
                lines: part.lines.clone(),
                origin: (text.x, text.y),
                clip,
                color: frame.theme.foreground,
            });
            boxes.push(at);
        };
        if let Some(anchor) = hover
            && !parts.hover.lines.is_empty()
        {
            let size = box_size(parts.hover.cells, parts.hover.lines.len(), frame);
            let at = place(anchor, size, area, false);
            draw(&parts.hover, at, Corners::ALL, None, layer);
        }
        let mut menu_above = false;
        if let Some(anchor) = menu
            && let Some(open) = editor.popups().menu()
            && !parts.menu.lines.is_empty()
        {
            let size = box_size(parts.menu.cells, parts.menu.lines.len(), frame);
            let at = place(anchor, size, area, false);
            menu_above = at.y < anchor.y;
            let selected = open.selected().checked_sub(open.scroll());
            let doc = (!parts.doc.lines.is_empty())
                .then(|| box_size(parts.doc.cells, parts.doc.lines.len(), frame))
                .and_then(|size| beside(at, size, area, menu_above));
            let (menu_corners, doc_corners) =
                doc.map_or((Corners::ALL, Corners::ALL), |doc| join_corners(at, doc));
            draw(&parts.menu, at, menu_corners, selected, layer);
            if let Some(doc) = doc {
                draw(&parts.doc, doc, doc_corners, None, layer);
            }
        }
        if let Some(anchor) = cursor
            && !parts.signature.lines.is_empty()
        {
            let size = box_size(parts.signature.cells, parts.signature.lines.len(), frame);
            let at = place(anchor, size, area, !menu_above);
            draw(&parts.signature, at, Corners::ALL, None, layer);
        }
    }

    fn hit(
        &self,
        _editor: &Editor,
        _area: Rect,
        _frame: &Frame<'_>,
        _text: &TextSystem,
        point: (f32, f32),
    ) -> Option<Hit> {
        self.boxes
            .borrow()
            .iter()
            .any(|&at| contains(at, point))
            .then_some(Hit::Popup)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_go_below_and_flip_above_without_room() {
        let area = Rect::new(0.0, 0.0, 200.0, 100.0);
        let anchor = Rect::new(50.0, 20.0, 8.0, 20.0);
        assert_eq!(
            place(anchor, (60.0, 30.0), area, false),
            Rect::new(45.0, 40.0, 60.0, 30.0)
        );
        assert_eq!(
            place(anchor, (60.0, 70.0), area, false),
            Rect::new(45.0, 40.0, 60.0, 70.0)
        );
        let low = Rect::new(50.0, 70.0, 8.0, 20.0);
        assert_eq!(
            place(low, (60.0, 30.0), area, false),
            Rect::new(45.0, 40.0, 60.0, 30.0)
        );
        assert_eq!(
            place(low, (60.0, 30.0), area, true),
            Rect::new(45.0, 40.0, 60.0, 30.0)
        );
        assert_eq!(
            place(anchor, (60.0, 30.0), area, true),
            Rect::new(45.0, 40.0, 60.0, 30.0)
        );
        let right = Rect::new(190.0, 20.0, 8.0, 20.0);
        assert_eq!(
            place(right, (60.0, 30.0), area, false),
            Rect::new(140.0, 40.0, 60.0, 30.0)
        );
        assert_eq!(
            place(right, (300.0, 30.0), area, false),
            Rect::new(0.0, 40.0, 300.0, 30.0)
        );
    }

    fn corners([top_left, top_right, bottom_left, bottom_right]: [bool; 4]) -> Corners {
        Corners {
            top_left,
            top_right,
            bottom_left,
            bottom_right,
        }
    }

    #[test]
    fn documentation_right_of_a_menu_below_squares_the_covered_join_corners() {
        let menu = Rect::new(10.0, 20.0, 100.0, 80.0);
        let doc = Rect::new(110.0, 20.0, 60.0, 40.0);
        assert_eq!(
            join_corners(menu, doc),
            (
                corners([true, false, true, true]),
                corners([false, true, false, true])
            )
        );
        let tall = Rect::new(110.0, 20.0, 60.0, 120.0);
        assert_eq!(
            join_corners(menu, tall),
            (
                corners([true, false, true, false]),
                corners([false, true, true, true])
            )
        );
        let even = Rect::new(110.0, 20.0, 60.0, 80.0);
        assert_eq!(join_corners(menu, even), (Corners::LEFT, Corners::RIGHT));
    }

    #[test]
    fn documentation_left_of_a_menu_mirrors_the_join() {
        let menu = Rect::new(100.0, 20.0, 100.0, 80.0);
        let doc = Rect::new(40.0, 20.0, 60.0, 40.0);
        assert_eq!(
            join_corners(menu, doc),
            (
                corners([false, true, true, true]),
                corners([true, false, true, false])
            )
        );
        let tall = Rect::new(40.0, 20.0, 60.0, 120.0);
        assert_eq!(
            join_corners(menu, tall),
            (
                corners([false, true, false, true]),
                corners([true, false, true, true])
            )
        );
    }

    #[test]
    fn a_menu_above_aligns_bottoms_so_the_top_join_corners_decide() {
        let menu = Rect::new(10.0, 100.0, 100.0, 80.0);
        let doc = Rect::new(110.0, 140.0, 60.0, 40.0);
        assert_eq!(
            join_corners(menu, doc),
            (
                corners([true, true, true, false]),
                corners([false, true, false, true])
            )
        );
        let tall = Rect::new(110.0, 60.0, 60.0, 120.0);
        assert_eq!(
            join_corners(menu, tall),
            (
                corners([true, false, true, false]),
                corners([true, true, false, true])
            )
        );
        let left = Rect::new(-50.0, 140.0, 60.0, 40.0);
        assert_eq!(
            join_corners(menu, left),
            (
                corners([true, true, false, true]),
                corners([true, false, true, false])
            )
        );
        assert_eq!(
            join_corners(menu, Rect::new(110.0, 100.0, 60.0, 80.0)).0,
            Corners::LEFT
        );
    }

    #[test]
    fn rows_cut_parameters_first_then_the_end() {
        let text = "push(&mut self, value: T) -> R";
        let params = Some(5..24);
        let shown = |room| fit(text, params.clone(), room).0;
        assert_eq!(shown(40), text);
        assert_eq!(shown(29), "push(&mut self, value:…) -> R");
        assert_eq!(shown(12), "push(…) -> R");
        assert_eq!(shown(10), "push(…) -…");
        assert_eq!(shown(0), "");
        assert_eq!(fit(text, None, 10).0, "push(&mut…");
        let (_, placed) = fit(text, params.clone(), 12);
        assert_eq!(placed, [(0..5, 0), (24..30, 8)]);
        assert_eq!(
            placed_in(&placed, &(0..4)),
            std::iter::once(0..4).collect::<Vec<_>>()
        );
        assert_eq!(placed_in(&placed, &(3..26)), [3..5, 8..10]);
        assert_eq!(placed_in(&placed, &(6..20)), Vec::<Range<usize>>::new());
        let (out, placed) = fit("é(ü, ö) -> x", Some(3..9), 9);
        assert_eq!(out, "é(…) -> x");
        assert_eq!(
            placed_in(&placed, &(0..2)),
            std::iter::once(0..2).collect::<Vec<_>>()
        );
    }

    #[test]
    fn text_is_cut_with_an_ellipsis() {
        assert_eq!(cut("abc", 3), "abc");
        assert_eq!(cut("abcd", 3), "ab…");
        assert_eq!(cut("abcd", 0), "");
    }
}
