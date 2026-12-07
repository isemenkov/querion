use querion_core::RopeSlice;
use querion_core::grapheme::snap_to_grapheme_next;
use querion_editor::{Dashboard, DashboardRow, Editor};
use querion_render::{ColorSpan, Face, ImageDraw, Layer, Rect, TextRun, TextSystem};

use crate::component::{Component, Frame, Over, Size, is_empty, push_clipped};
use crate::hit::{Hit, contains};
use crate::lines::{Lines, Shaped};
use querion_render::convert;

const VERSION: &str = concat!("Querion ", env!("CARGO_PKG_VERSION"));
const GAP: &str = "  ";
const LOGO_LINES: usize = 16;
const LOGO_SHARE: f32 = 0.35;
/// Fewer lines than this leave the logo out.
const LOGO_MIN_LINES: usize = 24;
/// Cells the selection reaches past the rows on each side.
const MARGIN: usize = 1;

/// The dashboard over the panes, centred in their area on the window's
/// background: the logo when the area has `LOGO_MIN_LINES` lines (at
/// most `LOGO_LINES` and `LOGO_SHARE` of them; its space kept while the
/// image is not there yet), the version, then the menu. A row is its key
/// in `picker-match`, its label and its keys in the status text color;
/// the selected row lies on the selection color. Lines that do not fit
/// are cut from the bottom, a label too long for the window from the left
/// after a `…`.
#[derive(Debug, Default, Clone, Copy)]
pub struct DashboardBox;

/// Where the parts go in an area, in lines from the top of the content.
#[derive(Debug, Clone, PartialEq)]
struct Plan {
    /// The logo's box, centred in a whole number of lines.
    logo: Option<LogoRect>,
    version_y: f32,
    /// The rows' text column and the y of the first row line.
    x: f32,
    rows_y: f32,
    /// Rows that fit.
    lines: usize,
    /// The cells a label is drawn in and those of the keys column.
    label_cells: usize,
    keys_cells: usize,
    width: f32,
}

/// The lines the logo takes in an area `fit` lines high; 0 leaves it out.
fn logo_lines(fit: usize) -> usize {
    if fit >= LOGO_MIN_LINES {
        LOGO_LINES.min(convert::usize_from_f32(
            (convert::f32_from_usize(fit) * LOGO_SHARE).floor(),
        ))
    } else {
        0
    }
}

/// Where the logo is drawn: `rect` in logical pixels on whole physical
/// pixels, `size` its width and height in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
struct LogoRect {
    rect: Rect,
    size: (u32, u32),
}

/// The logo in `lines` lines from `top`, as high as they are in whole
/// physical pixels unless the area is too narrow for its aspect, its
/// edges on physical pixels so a copy of `size` is drawn 1:1.
fn logo_rect(area: Rect, top: f32, lines: usize, frame: &Frame<'_>) -> LogoRect {
    let scale = if frame.scale > 0.0 { frame.scale } else { 1.0 };
    let (source_width, source_height) = frame.logo_source.unwrap_or((1, 1));
    let aspect = f64::from(source_width) / f64::from(source_height.max(1));
    let box_height = convert::f32_from_usize(lines) * frame.line_height;
    let mut height = (f64::from(box_height * scale).round()).max(1.0);
    let mut width = (height * aspect).round().max(1.0);
    let room = f64::from(area.width * scale).floor().max(1.0);
    if width > room {
        width = room;
        height = (width / aspect).round().max(1.0);
    }
    let (width, height) = (convert::f32_from_f64(width), convert::f32_from_f64(height));
    let x = ((area.x + (area.width - width / scale) / 2.0) * scale).floor();
    let y = ((top + (box_height - height / scale) / 2.0) * scale).round();
    LogoRect {
        rect: Rect::new(x / scale, y / scale, width / scale, height / scale),
        size: (convert::u32_from_f32(width), convert::u32_from_f32(height)),
    }
}

impl DashboardBox {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    fn plan(dashboard: &Dashboard, area: Rect, frame: &Frame<'_>) -> Option<Plan> {
        let line_height = frame.line_height;
        if is_empty(area) || line_height <= 0.0 {
            return None;
        }
        let fit = convert::usize_from_f32((area.height / line_height).floor());
        let logo_lines = logo_lines(fit);
        let rows = dashboard.rows().len();
        let head = if logo_lines > 0 { logo_lines + 1 } else { 0 };
        let above = head + 2;
        let total = above + rows;
        let top = area.y + convert::f32_from_usize(fit.saturating_sub(total) / 2) * line_height;
        let logo = (logo_lines > 0).then(|| logo_rect(area, top, logo_lines, frame));
        let version_y = top + convert::f32_from_usize(head) * line_height;
        let rows_y = top + convert::f32_from_usize(above) * line_height;
        let lines = rows.min(fit.saturating_sub(above));
        let keys_cells = dashboard
            .rows()
            .iter()
            .map(|row| row.keys.chars().count())
            .max()
            .unwrap_or(0);
        let longest = dashboard
            .rows()
            .iter()
            .map(|row| row.label.chars().count())
            .max()
            .unwrap_or(0);
        let fixed = 1 + 2 * GAP.len() + keys_cells;
        let room = if frame.cell_width > 0.0 {
            convert::usize_from_f32((area.width / frame.cell_width).floor())
                .saturating_sub(2 * MARGIN)
        } else {
            usize::MAX
        };
        let label_cells = longest.min(room.saturating_sub(fixed)).max(1);
        let cells = fixed + label_cells;
        let width = convert::f32_from_usize(cells) * frame.cell_width;
        let x = area.x + ((area.width - width) / 2.0).max(0.0).floor();
        Some(Plan {
            logo,
            version_y,
            x,
            rows_y,
            lines,
            label_cells,
            keys_cells,
            width,
        })
    }

    /// The box a row's selection fills, before clipping.
    fn row_rect(plan: &Plan, line: usize, frame: &Frame<'_>) -> Rect {
        let margin = convert::f32_from_usize(MARGIN) * frame.cell_width;
        Rect::new(
            plan.x - margin,
            plan.rows_y + convert::f32_from_usize(line) * frame.line_height,
            plan.width + 2.0 * margin,
            frame.line_height,
        )
    }

    fn row_text(row: &DashboardRow, plan: &Plan, frame: &Frame<'_>) -> (String, Vec<ColorSpan>) {
        let mut text = String::new();
        text.push(row.key);
        let mut spans = vec![ColorSpan {
            bytes: 0..text.len(),
            color: frame.theme.picker_match,
            face: Face::Regular,
        }];
        text.push_str(GAP);
        let label = cut_left(&row.label, plan.label_cells);
        let len = label.chars().count();
        text.push_str(&label);
        if !row.keys.is_empty() {
            text.extend(std::iter::repeat_n(
                ' ',
                plan.label_cells.saturating_sub(len),
            ));
            text.push_str(GAP);
            let start = text.len();
            text.push_str(&row.keys);
            spans.push(ColorSpan {
                bytes: start..text.len(),
                color: frame.theme.status_foreground,
                face: Face::Regular,
            });
        }
        (text, spans)
    }
}

impl Component for DashboardBox {
    fn size(&self, _editor: &Editor, _frame: &Frame<'_>) -> Size {
        Size::Overlay(Over::Panes)
    }

    fn lines(&self, editor: &Editor, area: Rect, frame: &Frame<'_>, lines: &mut Lines) {
        let Some(dashboard) = editor.dashboard() else {
            return;
        };
        let Some(plan) = Self::plan(dashboard, area, frame) else {
            return;
        };
        lines.push(0, VERSION);
        for (n, row) in dashboard.rows().iter().take(plan.lines).enumerate() {
            let (text, spans) = Self::row_text(row, &plan, frame);
            lines.push_colored(n + 1, RopeSlice::from(text.as_str()), spans);
        }
    }

    fn render(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
        layer: &mut Layer,
    ) {
        let Some(dashboard) = editor.dashboard() else {
            return;
        };
        let Some(plan) = Self::plan(dashboard, area, frame) else {
            return;
        };
        push_clipped(&mut layer.under, area, frame.theme.background, area);
        if let (Some(logo), Some(image)) = (plan.logo, frame.logo) {
            layer.images.push(ImageDraw {
                image,
                rect: logo.rect,
            });
        }
        let first = shaped.lines().start;
        let Some(version) = shaped.get(0) else {
            return;
        };
        let version_x = area.x + ((area.width - version.width()) / 2.0).max(0.0).floor();
        layer.text.push(TextRun {
            lines: first..first + 1,
            origin: (version_x, plan.version_y),
            clip: area,
            color: frame.theme.foreground,
        });
        if dashboard.selected() < plan.lines {
            push_clipped(
                &mut layer.under,
                Self::row_rect(&plan, dashboard.selected(), frame),
                frame.theme.selection,
                area,
            );
        }
        if shaped.len() > 1 {
            layer.text.push(TextRun {
                lines: first + 1..first + shaped.len(),
                origin: (plan.x, plan.rows_y),
                clip: area,
                color: frame.theme.foreground,
            });
        }
    }

    fn logo_size(&self, editor: &Editor, area: Rect, frame: &Frame<'_>) -> Option<(u32, u32)> {
        let dashboard = editor.dashboard()?;
        Self::plan(dashboard, area, frame)?
            .logo
            .map(|logo| logo.size)
    }

    fn hit(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        _text: &TextSystem,
        point: (f32, f32),
    ) -> Option<Hit> {
        let dashboard = editor.dashboard()?;
        if !contains(area, point) {
            return None;
        }
        let row = Self::plan(dashboard, area, frame).and_then(|plan| {
            (0..plan.lines).find(|&n| contains(Self::row_rect(&plan, n, frame), point))
        });
        Some(Hit::Dashboard { row })
    }
}

/// `text` in at most `cells` chars, cut at the left after a `…`.
fn cut_left(text: &str, cells: usize) -> String {
    let len = text.chars().count();
    if len <= cells {
        return text.to_owned();
    }
    if cells <= 1 {
        return "…".to_owned();
    }
    let cut = snap_to_grapheme_next(RopeSlice::from(text), len - (cells - 1));
    let rest: String = text.chars().skip(cut).collect();
    format!("…{rest}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;

    fn frame(theme: &Theme, icons: bool) -> Frame<'_> {
        Frame {
            size: (800.0, 600.0),
            line_height: 20.0,
            cell_width: 10.0,
            cursor_visible: true,
            theme,
            options: crate::component::Options {
                icons,
                ..crate::component::Options::default()
            },
            places: crate::component::Places::default(),
            logo: None,
            logo_source: None,
            spinner: 0,
            scale: 1.0,
        }
    }

    fn drawn(row: &DashboardRow, label_cells: usize) -> String {
        let theme = Theme::default();
        let frame = frame(&theme, false);
        let plan = Plan {
            logo: None,
            version_y: 0.0,
            x: 0.0,
            rows_y: 0.0,
            lines: 1,
            label_cells,
            keys_cells: 0,
            width: 0.0,
        };
        DashboardBox::row_text(row, &plan, &frame).0
    }

    #[test]
    fn a_row_is_its_key_label_and_keys_with_the_label_cut_from_the_left() {
        let row = DashboardRow {
            key: 'f',
            label: "Find file".to_owned(),
            keys: "space f".to_owned(),
            action: querion_editor::DashboardAction::NewFile,
        };
        assert_eq!(drawn(&row, 12), "f  Find file     space f");
        assert_eq!(drawn(&row, 5), "f  …file  space f");
    }

    #[test]
    fn the_logo_takes_a_share_of_the_lines_up_to_sixteen() {
        assert_eq!(logo_lines(23), 0);
        assert_eq!(logo_lines(24), 8);
        assert_eq!(logo_lines(32), 11);
        assert_eq!(logo_lines(46), 16);
        assert_eq!(logo_lines(200), 16);
    }

    #[test]
    fn the_logo_lies_on_whole_physical_pixels_with_the_art_aspect() {
        let theme = Theme::default();
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let frame = Frame {
                scale,
                line_height: 19.3,
                logo_source: Some((1228, 1281)),
                ..frame(&theme, false)
            };
            let area = Rect::new(13.4, 7.7, 801.3, 655.0);
            let logo = logo_rect(area, 21.1, 16, &frame);
            let (width, height) = logo.size;
            assert_eq!(
                height,
                convert::u32_from_f32((16.0 * 19.3 * scale).round()),
                "{scale}"
            );
            let [left, top, right, bottom] = logo.rect.to_physical(scale);
            assert_eq!(
                (right - left, bottom - top),
                (
                    i32::try_from(width).unwrap_or(i32::MAX),
                    i32::try_from(height).unwrap_or(i32::MAX)
                )
            );
            for edge in [logo.rect.x, logo.rect.y] {
                let physical = edge * scale;
                assert!(
                    (physical - physical.round()).abs() < 1e-3,
                    "{edge} at {scale}"
                );
            }
            let aspect = f64::from(width) / f64::from(height);
            assert!(
                (aspect - 1228.0 / 1281.0).abs() < 1.0 / f64::from(height),
                "{aspect}"
            );
            let centre = logo.rect.x + logo.rect.width / 2.0;
            assert!((centre - (area.x + area.width / 2.0)).abs() <= 1.0 / scale);
        }
    }

    #[test]
    fn a_narrow_area_shrinks_the_logo_to_its_width() {
        let theme = Theme::default();
        let frame = Frame {
            scale: 1.5,
            logo_source: Some((1228, 1281)),
            ..frame(&theme, false)
        };
        let logo = logo_rect(Rect::new(0.0, 0.0, 100.3, 600.0), 0.0, 16, &frame);
        assert_eq!(logo.size, (150, 156));
    }

    #[test]
    fn labels_are_cut_at_the_left() {
        assert_eq!(cut_left("/a/b/c", 6), "/a/b/c");
        assert_eq!(cut_left("/a/b/c", 4), "…b/c");
        assert_eq!(cut_left("/a/b/c", 1), "…");
        assert_eq!(cut_left("ae\u{301}bc", 3), "…bc");
    }
}
