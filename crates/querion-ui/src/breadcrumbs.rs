use querion_editor::symbols::kind_capture;
use querion_editor::{BreadcrumbPart, Breadcrumbs, Editor, NOT_A_SYMBOL, ViewId};
use querion_render::{Carets, Layer, Rect, Rgba, TextRun};

use crate::component::{BreadcrumbsMode, Frame, push_clipped};
use crate::icons::Icon;
use crate::lines::{Lines, Shaped};

const PADDING: (f32, f32) = (8.0, 2.0);
const MORE: &str = "…";
/// The lines every header pushes before its parts: the separator and
/// the `…` mark.
const SEPARATOR_LINE: usize = 0;
const MORE_LINE: usize = 1;
const FIRST_PART: usize = 2;

/// What a header row shows, in the order of its lines after the
/// separator and the `…` mark: each directory, the file's icon, name
/// and marks, each symbol's icon and name.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    dirs: usize,
    file: bool,
    symbols: Vec<u32>,
    icon: Option<querion_editor::FileIcon>,
}

impl Row {
    fn of(crumbs: &Breadcrumbs, mode: BreadcrumbsMode) -> Self {
        Self {
            dirs: if mode == BreadcrumbsMode::Full {
                crumbs.dirs.len()
            } else {
                0
            },
            file: matches!(mode, BreadcrumbsMode::Full | BreadcrumbsMode::File),
            symbols: crumbs.symbols.iter().map(|crumb| crumb.kind).collect(),
            icon: crumbs.icon,
        }
    }

    const fn lines(&self) -> usize {
        FIRST_PART + self.dirs + if self.file { 3 } else { 0 } + 2 * self.symbols.len()
    }

    const fn file_line(&self) -> usize {
        FIRST_PART + self.dirs
    }

    const fn symbol_line(&self, n: usize) -> usize {
        self.file_line() + if self.file { 3 } else { 0 } + 2 * n
    }
}

/// The breadcrumbs over one view: the directories down to its document,
/// the file with its icon and marks, the symbols holding the primary
/// cursor with their kind icons, `›` between every two parts.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Header {
    view: ViewId,
    focused: bool,
}

/// Where each part of a drawn header lies, left to right, and what a
/// click there opens.
pub(crate) type Spans = Vec<(f32, f32, BreadcrumbPart)>;

impl Header {
    pub(crate) const fn new(view: ViewId, focused: bool) -> Self {
        Self { view, focused }
    }

    /// The height of a header row.
    pub(crate) fn height(line_height: f32) -> f32 {
        line_height + 2.0 * PADDING.1
    }

    pub(crate) fn lines(self, editor: &Editor, frame: &Frame<'_>, lines: &mut Lines) {
        let Some(crumbs) = editor.breadcrumbs(self.view) else {
            return;
        };
        let icons = frame.options.icons;
        let row = Row::of(&crumbs, frame.options.breadcrumbs);
        lines.push(SEPARATOR_LINE, Icon::Crumb.show(icons));
        lines.push(MORE_LINE, MORE);
        let mut n = FIRST_PART;
        for (name, _) in crumbs.dirs.iter().take(row.dirs) {
            lines.push(n, name);
            n += 1;
        }
        if row.file {
            let icon = crumbs
                .icon
                .filter(|_| icons)
                .map_or("", |icon| Icon::File(icon).show(true));
            lines.push(n, icon);
            lines.push(n + 1, &crumbs.file);
            let mut marks = String::new();
            for (icon, shown) in [
                (Icon::Modified, crumbs.modified),
                (Icon::ReadOnly, crumbs.read_only),
            ] {
                if shown {
                    marks.push(' ');
                    marks.push_str(icon.show(icons));
                }
            }
            lines.push(n + 2, &marks);
            n += 3;
        }
        for crumb in &crumbs.symbols {
            let icon = if crumb.kind == NOT_A_SYMBOL {
                ""
            } else {
                Icon::Symbol(crumb.kind).show(icons)
            };
            lines.push(n, icon);
            lines.push(n + 1, &crumb.name);
            n += 2;
        }
    }

    /// Draws the row fitted into `area` and gives each drawn part's span;
    /// `hovered` is drawn in the foreground on the current line color.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn render(
        self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
        hovered: Option<BreadcrumbPart>,
        layer: &mut Layer,
    ) -> Spans {
        push_clipped(&mut layer.under, area, frame.theme.background, area);
        let Some(crumbs) = editor.breadcrumbs(self.view) else {
            return Vec::new();
        };
        let row = Row::of(&crumbs, frame.options.breadcrumbs);
        if shaped.len() != row.lines() {
            return Vec::new();
        }
        let width = |n: usize| shaped.get(n).map_or(0.0, |line| line.width());
        let gap = frame.cell_width;
        let icon_gap = |n: usize| if width(n) > 0.0 { width(n) + gap } else { 0.0 };
        let file = row.file_line();
        let widths = Widths {
            separator: width(SEPARATOR_LINE) + 2.0 * gap,
            more: width(MORE_LINE),
            dirs: (0..row.dirs).map(|n| width(FIRST_PART + n)).collect(),
            file: row
                .file
                .then(|| (icon_gap(file) + width(file + 2), width(file + 1))),
            symbols: (0..row.symbols.len())
                .map(|n| {
                    let at = row.symbol_line(n);
                    (icon_gap(at), width(at + 1))
                })
                .collect(),
        };
        let fit = fit(&widths, area.width - 2.0 * PADDING.0);
        let theme = frame.theme;
        let dim = theme.status_inactive_foreground;
        let bright = |part: BreadcrumbPart| {
            if self.focused || hovered == Some(part) {
                theme.foreground
            } else {
                dim
            }
        };
        let first = shaped.lines().start;
        let y = area.y + PADDING.1;
        let run = |layer: &mut Layer, line: usize, x: f32, clip: Rect, color: Rgba| {
            layer.text.push(TextRun {
                lines: first + line..first + line + 1,
                origin: (x, y),
                clip,
                color,
            });
        };
        let mut parts: Vec<(BreadcrumbPart, Vec<Piece>)> = Vec::new();
        if fit.dirs > 0 {
            parts.push((
                BreadcrumbPart::Dir(fit.dirs - 1),
                vec![Piece::text(MORE_LINE, widths.more)],
            ));
        }
        for (n, &width) in widths.dirs.iter().enumerate().skip(fit.dirs) {
            parts.push((
                BreadcrumbPart::Dir(n),
                vec![Piece::text(FIRST_PART + n, width)],
            ));
        }
        if let Some((_, name)) = widths.file {
            let mut pieces = Vec::new();
            if width(file) > 0.0 {
                let color = row.icon.map_or(theme.foreground, |icon| {
                    icon.color()
                        .map_or(theme.explorer_dir, |color| theme.file_icon(color))
                });
                pieces.push(Piece::icon(file, width(file) + gap, color));
            }
            match fit.file_name {
                Some(room) => {
                    pieces.push(Piece::text(MORE_LINE, widths.more));
                    let start = shaped
                        .get(file + 1)
                        .map_or(name, |line| cut_start(line.carets(), name, room));
                    pieces.push(Piece {
                        line: file + 1,
                        width: name - start,
                        skip: start,
                        color: None,
                    });
                }
                None => pieces.push(Piece::text(file + 1, name)),
            }
            pieces.push(Piece::text(file + 2, width(file + 2)));
            parts.push((BreadcrumbPart::File, pieces));
        }
        if fit.symbols > 0 {
            parts.push((
                BreadcrumbPart::Symbol(fit.symbols - 1),
                vec![Piece::text(MORE_LINE, widths.more)],
            ));
        }
        for n in fit.symbols..row.symbols.len() {
            let at = row.symbol_line(n);
            let color = kind_capture(row.symbols[n])
                .and_then(|capture| theme.syntax_style(capture))
                .and_then(|style| style.color)
                .unwrap_or(theme.foreground);
            let mut pieces = vec![Piece::icon(at, widths.symbols[n].0, color)];
            let name = widths.symbols[n].1;
            match fit.last_name.filter(|_| n + 1 == row.symbols.len()) {
                Some(room) => {
                    let end = shaped
                        .get(at + 1)
                        .map_or(0.0, |line| cut_end(line.carets(), room));
                    pieces.push(Piece::text(at + 1, end));
                    pieces.push(Piece::text(MORE_LINE, widths.more));
                }
                None => pieces.push(Piece::text(at + 1, name)),
            }
            parts.push((BreadcrumbPart::Symbol(n), pieces));
        }
        let mut spans = Vec::with_capacity(parts.len());
        let mut x = area.x + PADDING.0;
        for (n, (part, pieces)) in parts.into_iter().enumerate() {
            if n > 0 {
                run(layer, SEPARATOR_LINE, x + gap, area, dim);
                x += widths.separator;
            }
            let start = x;
            let total: f32 = pieces.iter().map(|piece| piece.width).sum();
            if hovered == Some(part) {
                let back = Rect::new(start - gap / 2.0, area.y, total + gap, area.height);
                push_clipped(&mut layer.under, back, theme.current_line, area);
            }
            let text_color = match part {
                BreadcrumbPart::Dir(_) if hovered != Some(part) => dim,
                _ => bright(part),
            };
            for piece in pieces.into_iter().filter(|piece| piece.width > 0.0) {
                let color = match piece.color {
                    Some(color) if self.focused => color,
                    Some(_) => dim,
                    None if piece.line == MORE_LINE && hovered != Some(part) => dim,
                    None => text_color,
                };
                let clip = Rect::new(x, area.y, piece.width, area.height);
                let clip = intersect(clip, area);
                run(layer, piece.line, x - piece.skip, clip, color);
                x += piece.width;
            }
            spans.push((start, x, part));
        }
        spans
    }
}

/// One run of a part: a line, the width it takes, how much of its start
/// is cut off, its own color.
#[derive(Debug, Clone, Copy)]
struct Piece {
    line: usize,
    width: f32,
    skip: f32,
    color: Option<Rgba>,
}

impl Piece {
    const fn text(line: usize, width: f32) -> Self {
        Self {
            line,
            width,
            skip: 0.0,
            color: None,
        }
    }

    const fn icon(line: usize, width: f32, color: Rgba) -> Self {
        Self {
            line,
            width,
            skip: 0.0,
            color: Some(color),
        }
    }
}

fn intersect(a: Rect, b: Rect) -> Rect {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right = (a.x + a.width).min(b.x + b.width);
    let bottom = (a.y + a.height).min(b.y + b.height);
    Rect::new(x, y, (right - x).max(0.0), (bottom - y).max(0.0))
}

/// The widths of a header's parts: the separator with its spaces, the
/// `…` mark, each directory, the file's icon and marks then its name,
/// each symbol's icon then its name.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Widths {
    pub(crate) separator: f32,
    pub(crate) more: f32,
    pub(crate) dirs: Vec<f32>,
    pub(crate) file: Option<(f32, f32)>,
    pub(crate) symbols: Vec<(f32, f32)>,
}

/// How a header fits its room: the outer directories and symbols
/// hidden behind one `…` each, and the room left for the file name cut
/// at its left and for the innermost symbol's name cut at its right.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Fit {
    pub(crate) dirs: usize,
    pub(crate) symbols: usize,
    pub(crate) file_name: Option<f32>,
    pub(crate) last_name: Option<f32>,
}

impl Widths {
    /// The row's width with `fit`, the cut names taking their room.
    #[allow(clippy::cast_precision_loss)]
    fn total(&self, fit: Fit) -> f32 {
        let mut parts: Vec<f32> = Vec::new();
        if fit.dirs > 0 {
            parts.push(self.more);
        }
        parts.extend(&self.dirs[fit.dirs.min(self.dirs.len())..]);
        if let Some((fixed, name)) = self.file {
            parts.push(fixed + fit.file_name.map_or(name, |room| self.more + room));
        }
        if fit.symbols > 0 {
            parts.push(self.more);
        }
        let shown = &self.symbols[fit.symbols.min(self.symbols.len())..];
        for (n, &(fixed, name)) in shown.iter().enumerate() {
            let last = n + 1 == shown.len();
            let name = match fit.last_name {
                Some(room) if last => room + self.more,
                _ => name,
            };
            parts.push(fixed + name);
        }
        parts.iter().sum::<f32>() + self.separator * parts.len().saturating_sub(1) as f32
    }
}

/// Fits `widths` into `room`: drops outer directories, outermost first,
/// then outer symbols, keeping the innermost, then cuts the file name
/// down to `…`, then the innermost symbol's name.
pub(crate) fn fit(widths: &Widths, room: f32) -> Fit {
    let mut fit = Fit::default();
    for dirs in 0..=widths.dirs.len() {
        fit.dirs = dirs;
        if widths.total(fit) <= room {
            return fit;
        }
    }
    for symbols in 1..widths.symbols.len() {
        fit.symbols = symbols;
        if widths.total(fit) <= room {
            return fit;
        }
    }
    if let Some((_, name)) = widths.file {
        fit.file_name = Some(0.0);
        let left = room - widths.total(fit);
        if left >= 0.0 {
            fit.file_name = Some(left.min(name));
            return fit;
        }
    }
    if let Some(&(_, name)) = widths.symbols.last() {
        fit.last_name = Some(0.0);
        let left = room - widths.total(fit);
        fit.last_name = Some(left.clamp(0.0, name));
    }
    fit
}

/// The x where the end of a line `width` wide keeps at most `room`: the
/// start of its first grapheme that leaves no more.
pub(crate) fn cut_start(carets: &Carets, width: f32, room: f32) -> f32 {
    (0..=carets.len())
        .map(|offset| carets.x(offset))
        .find(|&x| width - x <= room + f32::EPSILON)
        .unwrap_or(width)
}

/// The x where the start of a line keeps at most `room`: the start of
/// the last grapheme that ends past it.
pub(crate) fn cut_end(carets: &Carets, room: f32) -> f32 {
    (0..=carets.len())
        .map(|offset| carets.x(offset))
        .take_while(|&x| x <= room + f32::EPSILON)
        .last()
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use querion_render::{TextSettings, TextSystem};

    use super::*;

    fn widths(dirs: &[f32], file: Option<(f32, f32)>, symbols: &[(f32, f32)]) -> Widths {
        Widths {
            separator: 3.0,
            more: 1.0,
            dirs: dirs.to_vec(),
            file,
            symbols: symbols.to_vec(),
        }
    }

    #[test]
    fn a_row_that_fits_keeps_every_part() {
        let all = widths(&[4.0, 4.0], Some((2.0, 6.0)), &[(2.0, 5.0)]);
        assert_eq!(all.total(Fit::default()), 4.0 + 4.0 + 8.0 + 7.0 + 9.0);
        assert_eq!(fit(&all, 32.0), Fit::default());
        assert_eq!(fit(&widths(&[], None, &[]), 0.0), Fit::default());
    }

    #[test]
    fn outer_directories_go_first_then_outer_symbols() {
        let all = widths(
            &[4.0, 4.0, 4.0],
            Some((2.0, 6.0)),
            &[(2.0, 5.0), (2.0, 5.0), (2.0, 5.0)],
        );
        let full = all.total(Fit::default());
        assert_eq!(full, 12.0 + 8.0 + 21.0 + 6.0 * 3.0);
        let fitted = |room: f32| {
            let fit = fit(&all, room);
            (fit.dirs, fit.symbols)
        };
        for (cut, expected) in [
            (0.0, (0, 0)),
            (1.0, (1, 0)),
            (3.0, (1, 0)),
            (4.0, (2, 0)),
            (10.0, (2, 0)),
            (11.0, (3, 0)),
            (17.0, (3, 0)),
            (18.0, (3, 1)),
            (23.0, (3, 1)),
            (24.0, (3, 2)),
            (33.0, (3, 2)),
        ] {
            assert_eq!(fitted(full - cut), expected, "{cut}");
        }
        let fit = fit(&all, full - 33.0);
        assert!(all.total(fit) <= full - 33.0);
        assert_eq!(fit.file_name, None);
        assert_eq!(fit.last_name, None);
    }

    #[test]
    fn the_file_name_is_cut_before_the_innermost_name() {
        let all = widths(&[4.0], Some((2.0, 10.0)), &[(2.0, 5.0), (2.0, 8.0)]);
        let tight = Fit {
            dirs: 1,
            symbols: 1,
            ..Fit::default()
        };
        let base = all.total(tight);
        assert_eq!(base, 1.0 + 12.0 + 1.0 + 10.0 + 9.0);
        let cut = fit(&all, base - 4.0);
        assert_eq!(cut.file_name, Some(5.0));
        assert_eq!(cut.last_name, None);
        assert!((all.total(cut) - (base - 4.0)).abs() < 1e-3);
        let gone = fit(&all, base - 11.0);
        assert_eq!(gone.file_name, Some(0.0));
        assert_eq!(gone.last_name, Some(5.0));
        let none = fit(&all, 0.0);
        assert_eq!(none.last_name, Some(0.0));
    }

    #[test]
    fn symbols_alone_cut_the_innermost_name() {
        let all = widths(&[], None, &[(2.0, 5.0), (2.0, 20.0)]);
        let cut = fit(&all, 15.0);
        assert_eq!(cut.symbols, 1);
        assert_eq!(cut.last_name, Some(15.0 - 1.0 - 3.0 - 2.0 - 1.0));
    }

    fn shaped(texts: &[&str]) -> TextSystem {
        let mut text = TextSystem::bundled_only(TextSettings {
            family: "JetBrains Mono".to_owned(),
            font_size: 14.0,
            line_height: 20.0,
            tab_width: 4,
            ligatures: true,
        });
        text.shape_visible(texts.iter().copied().enumerate());
        text
    }

    #[test]
    fn cuts_fall_on_grapheme_boundaries() {
        let text = shaped(&["abe\u{301}g", "日本語x"]);
        let cell = text.cell_width();
        let accent = text.visible_line(0).unwrap_or_else(|| panic!("no line"));
        let carets = accent.carets();
        let width = accent.width();
        assert!((cut_start(carets, width, 1.5 * cell) - carets.x(4)).abs() < 1e-3);
        assert!((cut_start(carets, width, 2.0 * cell) - carets.x(2)).abs() < 1e-3);
        assert!((cut_end(carets, 2.5 * cell) - carets.x(2)).abs() < 1e-3);
        assert!((cut_end(carets, 3.0 * cell) - carets.x(4)).abs() < 1e-3);
        let wide = text.visible_line(1).unwrap_or_else(|| panic!("no line"));
        let carets = wide.carets();
        let kanji = carets.x(1);
        assert!(kanji > 0.0);
        assert!((cut_end(carets, 1.5 * kanji) - kanji).abs() < 1e-3);
        let room = wide.width() - carets.x(2);
        assert!((cut_start(carets, wide.width(), room) - carets.x(2)).abs() < 1e-3);
        assert!((cut_start(carets, wide.width(), room - 1.0) - carets.x(3)).abs() < 1e-3);
    }
}
